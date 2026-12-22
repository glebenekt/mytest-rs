# MyTest Answers (Rust)

Разбор файлов MyTestX (`.mtf`) и веб-страница, которая показывает вопросы и правильные ответы.
Файл обрабатывается целиком в браузере (WASM) и никуда не отправляется.

## Структура

- `crates/core` — парсер `.mtf` (расшифровка, zlib, заголовок/темы, RTF, модель вопросов).
- `crates/cli` — консольный парсер, совместимый по JSON с исходным Python-скриптом.
- `crates/web` — фронтенд на Leptos (CSR) + Trunk.

## CLI

```bash
cargo run -p mytest-cli -- test.mtf result.json
```

## Сайт

```bash
rustup target add wasm32-unknown-unknown   # один раз
cargo install trunk                        # один раз

cd crates/web
trunk serve                                # http://127.0.0.1:8080
trunk build --release                      # готовый dist/ для хостинга
```

`data-wasm-opt="0"` в `index.html` отключает оптимизацию wasm-opt (чтобы сборка не зависела от скачивания бинарника).

## Тесты

```bash
cargo test -p mytest-core
```

## Лицензия

Проект распространяется под лицензией [Apache License 2.0](LICENSE).
Иконки Material Icons распространяются под Apache 2.0, подробности в [NOTICE](NOTICE).
