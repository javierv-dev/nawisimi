# Componentes de terceros del motor PaddleOCR

`nawisimi-ocr.exe`, la carpeta `models\` y las DLL de la CRT que están junto a `nawisimi.exe` forman el
motor opcional de PaddleOCR de nawisimi ([decisión 0011](https://github.com/javierv-dev/nawisimi/blob/main/docs/decisiones/0011-motor-paddleocr.md)).
nawisimi es MIT; estos componentes tienen sus propias licencias.

| Componente | Qué es | Licencia |
| --- | --- | --- |
| [oar-ocr](https://github.com/GreatV/oar-ocr) 0.12 | Biblioteca de OCR en Rust enlazada en `nawisimi-ocr.exe`; de ahí vienen también los modelos ONNX | Apache-2.0 |
| [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR) PP-OCRv5 | Los modelos de detección y reconocimiento (`models\*.onnx`) y el diccionario latino (`ppocrv5_latin_dict.txt`), convertidos a ONNX por oar-ocr (release v0.3.0) | Apache-2.0 |
| [ONNX Runtime](https://github.com/microsoft/onnxruntime) | Motor de inferencia, enlazado en `nawisimi-ocr.exe` | MIT |
| [ort](https://github.com/pykeio/ort) 2.0.0-rc.15 | Enlace de ONNX Runtime para Rust | Apache-2.0 o MIT |
| Redistribuibles de Visual C++ (`vcruntime140.dll`, `vcruntime140_1.dll`, `msvcp140.dll`, `msvcp140_1.dll`) | Biblioteca de ejecución de C/C++ de Microsoft, en despliegue local | Condiciones de redistribución de Visual Studio |
| `DirectML.dll` | La del sistema (Windows la incluye); no se distribuye con nawisimi | Microsoft |

Los textos completos de las licencias están en los enlaces. Las dependencias de Rust transitivas de
`nawisimi-ocr.exe` son las de `Cargo.lock` y mantienen cada una su licencia (en su mayoría MIT o Apache-2.0).
