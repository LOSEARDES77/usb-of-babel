- `Diseño compacto y portátil`: El esp32 pocket es ideal para proyectos de desarrollo de tamaño reducido y portabilidad.
- `Conectividad Wi-Fi y Bluetooth 5`: Soporte Wi-Fi 4 y Bluetooth 5 para una conexión inalámbrica estable en el esp32 pocket s3.
- `Procesador ESP32-S3 de doble núcleo`: CPU Xtensa® LX7 de doble núcleo para aplicaciones rápidas y eficientes en ESP32-S3 Pocket.
- `Compatibilidad con Arduino`: Integración sencilla con Arduino gracias a la biblioteca TFT_eSPI en el esp32 pocket.
- `Pantalla LCD IPS de 0,96 pulgadas`: Visualización clara con la pantalla LCD ST7735 IPS de 0,96 pulgadas en el esp32 s3 pocket board.

## Detalles del hardware del ESP32-S3 Pocket

- `Pantalla`: LCD IPS ST7735 de 0,96 pulgadas.
- `Host SPI`: `SPI2_HOST`.
- `Pinout SPI de la pantalla`:
  - `PIN_NUM_SCLK = 10`
  - `PIN_NUM_MOSI = 11`
  - `PIN_NUM_CS = 12`
  - `PIN_NUM_DC = 13`
  - `PIN_NUM_RST = 14`
- `Botón BOOT`: está conectado a `GP0`, se puede usar para cambiar entre modos.

## Comentarios de producto

- Se han dibujado con éxito ondas sinusoidales DMA a 100 fps.
- Pantalla y tarjeta SD funcionan perfectamente con ESPHome.
- La tarjeta SD funciona con un bus de 1 bit y es adecuada para muchas aplicaciones.

## Configuración de ejemplo para la tarjeta SD (1 bit)

- `clk_pin = GPIO17`
- `cmd_pin = GPIO18` (MOSI)
- `data0_pin = GPIO16` (MISO)
- `data3_pin = GPIO47` (CS)

## Notas

- El enlace del producto muestra una placa verde con pantalla integrada.
- La información de pines facilita conectar el display ST7735 y la tarjeta SD.
