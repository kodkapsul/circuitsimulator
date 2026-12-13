#include <Arduino.h>
#include <Wire.h>
#include <EEPROM.h>
#include <avr/sleep.h>
#include <avr/power.h>
#include "SSD1306Ascii.h"
#include "SSD1306AsciiWire.h"

#define I2C_ADDRESS 0x3C
SSD1306AsciiWire oled;

// --- Pin Tanımlamaları ---
const uint8_t PIN_FIRE      = 2;   // PD2 (INT0) -> Ateşleme & Uyandırma Butonu
const uint8_t PIN_UP        = 3;   // PD3 -> Watt Artır
const uint8_t PIN_DOWN      = 4;   // PD4 -> Watt Azalt
const uint8_t SENSE_EN_PIN  = 8;   // PB0 -> Soğuk ölçüm MOSFET (HIGH = Aktif)
const uint8_t PWM_PIN       = 9;   // PB1 (OC1A) -> Ana MOSFET (IRLS3036)
const uint8_t LED_PIN       = 13;   // PB5 -> Led (HIGH = Yakık)

const uint8_t PIN_BAT1      = A0;  // PC0 -> 1. Pil voltaj bölücü
const uint8_t PIN_BAT2      = A1;  // PC1 -> Toplam (2S) pil voltaj bölücü
const uint8_t PIN_COIL_ADC  = A2;  // PC2 -> Coil direnç ölçüm noktası

// --- Sabitler ve Kalibrasyon ---
const float R_REF                   = 10.0;   // Ölçüm referans direnci (Ohm)
const float OHM_KALIBRASYON_CARPANI = 3.26;   // Gerçek PCB'de AO3400A ile 1.0 civarına çekilir
const float OHM_SIFIR_OFSETI        = 0.00;   // Kısa devre ofset düzeltmesi

const float MIN_OHM                 = 0.30;   // Kısa devre sınırı
const float MAX_OHM                 = 3.00;   // Açık devre sınırı
const float MIN_WATT                = 5.0;    // Minimum güç
const float MAX_WATT                = 20.0;   // Maksimum güç
const float MIN_CELL_VOLT           = 3.10;   // Tek hücre minimum voltaj

const float BOLUCU_BAT1             = 2.0023;
const float BOLUCU_BAT2             = 3.1373;
const float ADC_REFERANS_VOLT       = 5.0;
const uint8_t ADC_ORNEK_SAYISI      = 8;

const unsigned long SLEEP_TIMEOUT   = 10000;  // 10 saniye sonra derin uyku
const unsigned long EEPROM_DELAY    = 3000;   // Watt değişiminden 3 sn sonra kaydet
const int EEPROM_ADDR_WATT          = 0;

// --- Durum Değişkenleri ---
float targetWatt            = 20.0;
float coilOhm               = 0.70;
float vCell1                = 0.0;
float vCell2                = 0.0;
float vTotal                = 0.0;

bool isFiring               = false;
bool wattChanged            = false;
unsigned long fireStartTime = 0;
unsigned long lastUiUpdate  = 0;
unsigned long lastActivity  = 0;
unsigned long lastWattEdit  = 0;
//String statusMsg            = "HAZIR";
const char* statusMsg     = "HAZIR";

const uint8_t floffySimgesi[] = {
  0b01111110, // Column 1
  0b10000001, // Column 2
  0b11110111, // Column 3
  0b10010101, // Column 4
  0b10010111, // Column 5
  0b11110010, // Column 6
  0b10000100, // Column 7
  0b01111000 // Column 8
};


// Uyandırma Kesmesi (INT0 - Pin 2)
void wakeUpISR() {
  // Sadece işlemciyi uykudan uyandırmak için kullanılır
}

void simgeYaz(const uint8_t* veri, uint8_t genislik) {
  for (uint8_t i = 0; i < genislik; i++) {
    oled.ssd1306WriteRam(veri[i]);
  }
}

void clearSimge(uint8_t genislik) {
  for (uint8_t i = 0; i < genislik; i++) {
    oled.ssd1306WriteRam(0x00);
  }
}

float readAdcAverage(uint8_t pin) {
  uint32_t sum = 0;
  for (uint8_t i = 0; i < ADC_ORNEK_SAYISI; i++) {
    sum += analogRead(pin);
  }
  return (float)sum / ADC_ORNEK_SAYISI;
}

void readBatteries() {
  float raw1 = readAdcAverage(PIN_BAT1);
  float raw2 = readAdcAverage(PIN_BAT2);

  vCell1 = (raw1 / 1023.0) * ADC_REFERANS_VOLT * BOLUCU_BAT1;
  vTotal = (raw2 / 1023.0) * ADC_REFERANS_VOLT * BOLUCU_BAT2;
  vCell2 = vTotal - vCell1;
  if (vCell2 < 0) vCell2 = 0;
}

float measureColdResistance() {
  OCR1A = 0; // Ana MOSFET kesinlikle kapalı
  delay(2);

  digitalWrite(SENSE_EN_PIN, HIGH); // Ölçüm MOSFET'ini aç
  delayMicroseconds(500);

  float rawCoil = readAdcAverage(PIN_COIL_ADC);
  digitalWrite(SENSE_EN_PIN, LOW);  // Ölçüm MOSFET'ini kapat

  float vDrain = (rawCoil / 1023.0) * ADC_REFERANS_VOLT * 2.0;
  if (vDrain < 0.20) return 999.0;

  float rCoil = R_REF * ((vTotal / vDrain) - 1.0);
  rCoil = (rCoil * OHM_KALIBRASYON_CARPANI) + OHM_SIFIR_OFSETI;

  if (rCoil < 0) rCoil = 0.0;
  return rCoil;
}

void updateDisplay() {
  oled.setCursor(0, 0);
  oled.print(F("GUC: "));
  oled.print(targetWatt, 1);
  oled.print(F(" W   "));

  oled.setCursor(0, 1);
  oled.print(F("COIL: "));
  if (coilOhm > MAX_OHM) oled.print(F("YOK     "));
  else if (coilOhm < MIN_OHM) oled.print(F("KISA DEV"));
  else {
    oled.print(coilOhm, 2);
    oled.print(F(" Ohm  "));
  }

  oled.setCursor(0, 2);
  oled.print(F("B1:"));
  oled.print(vCell1, 2);
  oled.print(F("V B2:"));
  oled.print(vCell2, 2);
  oled.print(F("V "));

  oled.setCursor(0, 3);
  oled.print(F("DURUM: "));
  oled.print(statusMsg);
  oled.print(F("      "));
}

// Derin Uyku Modu Fonksiyonu
void enterDeepSleep() {
  // 1. Tüm çıkışları güvenli şekilde kapat
  OCR1A = 0;
  digitalWrite(PWM_PIN, LOW);
  digitalWrite(SENSE_EN_PIN, LOW);

  // 2. Değişmiş ve henüz kaydedilmemiş Watt varsa EEPROM'a yaz
  if (wattChanged) {
    EEPROM.put(EEPROM_ADDR_WATT, targetWatt);
    wattChanged = false;
  }

  // 3. OLED Ekranı Kapat
  oled.clear();
  digitalWrite(LED_PIN, LOW); // LED'i kapat
  delay(20); // OLED'in kapanması için kısa bir gecikme
  oled.ssd1306WriteCmd(SSD1306_DISPLAYOFF);
  delay(20); // OLED'in tamamen kapanması için kısa bir gecikme
  // 4. ADC'yi kapat (Güç tasarrufu için)
  ADCSRA &= ~(1 << ADEN);

  // 5. Uyandırma kesmesini ayarla ve uykuya geç
  set_sleep_mode(SLEEP_MODE_PWR_DOWN);
  sleep_enable();
  attachInterrupt(digitalPinToInterrupt(PIN_FIRE), wakeUpISR, LOW);

  sleep_cpu(); // --- İŞLEMCİ BURADA UYUR ---

  // --- PIN_FIRE (D2) LOW OLUNCA BURADAN DEVAM EDER ---
  sleep_disable();
  detachInterrupt(digitalPinToInterrupt(PIN_FIRE));

  // 6. ADC ve OLED'i yeniden başlat
  ADCSRA |= (1 << ADEN);
  delay(20); // OLED'in tamamen açılması için kısa bir gecikme
  oled.ssd1306WriteCmd(SSD1306_DISPLAYON);
  oled.ssd1306WriteCmd(0xA1); // Yatay tarama yönünü ayarla
  oled.ssd1306WriteCmd(0xC8); // Dikey tarama yönünü ayarla
  oled.clear(); // OLED ekranı temizle

  readBatteries();
  coilOhm = measureColdResistance();
  statusMsg = "HAZIR";
  updateDisplay();
  lastActivity = millis();
}

void setup() {
  pinMode(PWM_PIN, OUTPUT);
  digitalWrite(PWM_PIN, LOW);

  pinMode(SENSE_EN_PIN, OUTPUT);
  digitalWrite(SENSE_EN_PIN, LOW); // Ölçüm MOSFET'i kapalı

  pinMode(PIN_FIRE, INPUT_PULLUP);
  pinMode(PIN_UP, INPUT_PULLUP);
  pinMode(PIN_DOWN, INPUT_PULLUP);
  pinMode(LED_PIN, OUTPUT);

  // Timer1: ~488 Hz Fast PWM (8 MHz, Prescaler 64, 8-bit)
  TCCR1A = (1 << COM1A1) | (1 << WGM10);
  TCCR1B = (1 << WGM12) | (1 << CS11) | (1 << CS10);
  OCR1A = 0;

  // EEPROM'dan kayıtlı Watt değerini oku
  float savedWatt = 0.0;
  EEPROM.get(EEPROM_ADDR_WATT, savedWatt);
  if (!isnan(savedWatt) && savedWatt >= MIN_WATT && savedWatt <= MAX_WATT) {
    targetWatt = savedWatt;
  } else {
    targetWatt = 15.0; // İlk açılış varsayılanı
    EEPROM.put(EEPROM_ADDR_WATT, targetWatt);
  }

  // OLED Başlatma
  Wire.begin();
  Wire.setClock(400000L);
  oled.begin(&Adafruit128x32, I2C_ADDRESS);
  oled.setFont(System5x7);
  oled.clear();

  readBatteries();
  coilOhm = measureColdResistance();
  updateDisplay();
  lastActivity = millis();
}


void loop() {
  bool firePressed = (digitalRead(PIN_FIRE) == LOW);
  bool upPressed   = (digitalRead(PIN_UP) == LOW);
  bool downPressed = (digitalRead(PIN_DOWN) == LOW);

  // --- Watt Ayar Butonları ---
  if (!firePressed) {
    if (upPressed) {
      targetWatt += 0.5;
      if (targetWatt > MAX_WATT) targetWatt = MAX_WATT;
      wattChanged = true;
      lastWattEdit = millis();
      lastActivity = millis();
      updateDisplay();
      delay(150);
    }
    if (downPressed) {
      targetWatt -= 0.5;
      if (targetWatt < MIN_WATT) targetWatt = MIN_WATT;
      wattChanged = true;
      lastWattEdit = millis();
      lastActivity = millis();
      updateDisplay();
      delay(150);
    }
  }

  // Gecikmeli EEPROM Kaydı (Tuş bırakıldıktan 3 sn sonra yazar)
  if (wattChanged && (millis() - lastWattEdit > EEPROM_DELAY)) {
    digitalWrite(LED_PIN, HIGH); // Kayıt sırasında LED yak
    //oled.setCursor(118, 1);
    //simgeYaz(floffySimgesi, sizeof(floffySimgesi));
    EEPROM.put(EEPROM_ADDR_WATT, targetWatt);
    wattChanged = false;
    //delay(500);
    //oled.setCursor(118, 1);
    //clearSimge(sizeof(floffySimgesi)); // Floffy simgesini sil
  }

  // --- Ateşleme Mantığı ---
  if (firePressed) {
    lastActivity = millis();

    if (!isFiring) {
      readBatteries();
      coilOhm = measureColdResistance();
      fireStartTime = millis();
      isFiring = true;
    }

    if (millis() - fireStartTime > 10000) {
      OCR1A = 0;
      statusMsg = "10sn LIMIT!";
    }
    else if (vCell1 < MIN_CELL_VOLT || vCell2 < MIN_CELL_VOLT) {
      OCR1A = 0;
      statusMsg = "ZAYIF PIL!";
    }
    else if (coilOhm > MAX_OHM) {
      OCR1A = 0;
      statusMsg = "ATOMIZER YOK";
    }
    else if (coilOhm < MIN_OHM) {
      OCR1A = 0;
      statusMsg = "KISA DEVRE!";
    }
    else {
      readBatteries();
      float maxPossibleWatt = (vTotal * vTotal) / coilOhm;
      float duty = targetWatt / maxPossibleWatt;

      if (duty > 1.0) duty = 1.0;
      if (duty < 0.0) duty = 0.0;

      OCR1A = (uint8_t)(duty * 255.0);
      statusMsg = "ATESLENIYOR";
    }
    updateDisplay();
  } 
  else {
    if (isFiring) {
      OCR1A = 0;
      isFiring = false;
      statusMsg = "HAZIR";
      readBatteries();
      updateDisplay();
    }

    // 30 saniye işlem yapılmazsa derin uykuya geç
    if (millis() - lastActivity > SLEEP_TIMEOUT) {

      enterDeepSleep();
    }

    // Bekleme modunda her 1 saniyede bir ekranı güncelle
    if (millis() - lastUiUpdate > 1000) {
      lastUiUpdate = millis();
      readBatteries();
      coilOhm = measureColdResistance();
      updateDisplay();
    }
  }
}
