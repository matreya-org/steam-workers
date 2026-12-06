# Cosmo Coder — бесплатные нейросети для кода с автопереключением

*English summary below.*

Программа на Rust для Windows, macOS и Linux, а также приложение для телефонов Android (см. раздел «Android»). Она сама подключает **бесплатные модели OpenRouter** к программе для кода [OpenCode](https://opencode.ai) (или Claude Code) и **сама переключает модель**, если одна перестала отвечать. Модель выбирать не нужно. OpenCode открывается в цветах Cosmo Coder (это обычная тема: другую можно выбрать в его настройках, сам OpenCode не меняется).

- **Простое окно для новичков.** Одна кнопка «Войти через OpenRouter» (ключ создаётся сам, с лимитом расходов $0.5) и одна кнопка «Открыть программу для кода». Есть галочка автозапуска.
- **GitHub и GitLab по кнопке** (пока только в сборках из ветки разработки, в выпусках ещё нет). Вход по коду, без паролей и ручных токенов. Нейросеть может отправить проект в репозиторий (`publish`), на компьютере также работают `git clone`, `pull` и `push`. Новый репозиторий создаётся закрытым; в уже существующий, куда эта папка ещё не отправлялась, программа пишет только с флагом `--existing`. Файлы, похожие на ключи и пароли, не отправляются (проверка по имени и виду, она не всесильна), чужие файлы не удаляются. Домашнюю папку, папки с ключами и данные самой программы отправить нельзя. Доступ выдаётся ко всем вашим репозиториям, и нейросеть может его прочитать.
- **Локальный роутер `free-auto`.** Работает на вашем компьютере (127.0.0.1), принимает запросы в формате OpenAI и Anthropic, берёт только бесплатные модели, при отказе пробует следующие, не отправляет наружу платные параметры. Приложенные PDF и другие файлы разбирает только бесплатный разборщик OpenRouter.
- **Ещё две модели от самого OpenCode.** В списке моделей рядом с `free-auto` есть DeepSeek V4.1 Flash Free и Hy4 flash Free: без аккаунта и ключа. OpenCode [заявляет](https://opencode.ai/docs/console/models), что запросы к ним не хранятся и не идут на обучение, и даёт их бесплатно «на ограниченное время». Выбираются вручную; автопереключение на них не действует. Остальные бесплатные модели OpenCode скрыты, подключение аккаунтов запрещено настройками, поэтому платные модели выключены.
- **Изолированная среда.** Программа для кода запускается со своей домашней папкой и своими настройками. Настоящий ключ OpenRouter в неё не попадает: ей выдаётся только одноразовый локальный токен.

## Быстрый старт
Скачайте архив для своей системы со страницы [Releases](https://github.com/matreya-org/cosmo-coder/releases) (пока это предварительные сборки без подписи разработчика) и распакуйте:

- **macOS (Apple Silicon и Intel):** положите `Cosmo Coder.app` в «Программы» (не запускайте из «Загрузок»: путь попадает в настройки программ). Первый запуск: двойной щелчок, затем «Системные настройки» → «Конфиденциальность и безопасность» → «Всё равно открыть».
- **Windows:** запустите `Cosmo Coder.exe` из распакованной папки. Если SmartScreen предупредит: «Подробнее» → «Выполнить в любом случае». Файл `cosmo-coder.exe` рядом нужен для git, публикации проектов и командной строки: не удаляйте его.
- **Linux:** `tar xzf cosmo-coder-*.tar.gz && ./cosmo-coder/cosmo-coder-gui` (нужен графический сеанс). Нужны системные библиотеки `libdbus-1`, `libxkbcommon`, OpenGL (есть в обычных рабочих столах).

Дальше в окне:
1. Нажмите **«Войти через OpenRouter»**, войдите на сайте (на английском) и нажмите «Authorize». Лимит $0.5 подставлен сам, не меняйте его. Если браузер показал пустую страницу, скопируйте ссылку из окна и откройте её в другом браузере.
2. Откройте раздел **«Программа для кода»** и нажмите **«Открыть программу для кода»**. Должен быть установлен [OpenCode Desktop](https://opencode.ai).

Проверить скачанное: сравните сумму из файла `SHA256SUMS` или выполните `gh attestation verify <файл> --repo matreya-org/cosmo-coder`.

Данные (состояние и журнал) лежат в `~/.cosmo-coder/` (переменная `COSMOCODER_HOME` меняет путь). Ключ хранится в системном хранилище (Связка ключей macOS, Диспетчер учётных данных Windows, Secret Service в Linux); если оно недоступно, ключ попадёт в файл с правами владельца.

**Обновление со старой версии (Steam Workers).** При первом запуске папка `~/.steam-workers/` сама переезжает в `~/.cosmo-coder/`, а ключ — в новую запись системного хранилища (`cosmo-coder`); журнал переноса лежит в `migrate.log` в папке данных. Старая переменная `STEAMWORKERS_HOME` по-прежнему читается. Если вернуться на старую версию, переименуйте папку обратно и войдите заново. На Android это новое приложение: войдите в нём заново, а старое «Steam Workers» удалите.

## Android
Предварительная версия для телефонов на arm64 (Android 8+): всё работает на самом телефоне, компьютер не нужен. Внутри приложения лежат OpenCode v2.4.3 и официальный Bun 1.4.5 без изменений, роутер `free-auto` и оболочка на Kotlin. В Google Play приложения нет: скачайте `cosmo-coder-android-*.apk` со страницы [Releases](https://github.com/matreya-org/cosmo-coder/releases) и установите вручную.

- **Вход:** «Войти и открыть OpenCode», затем «Authorize» на сайте OpenRouter. Лимит на ключе $0.5.
- **Локальная разработка:** нейросеть пишет код в рабочей папке на телефоне, в её оболочке есть `bun` и `bunx`. В окне OpenCode есть кнопка «Меню»: «Новый проект» создаёт папку проекта и открывает в ней сессию, «Предпросмотр сайта» показывает рабочую папку (в том числе готовый сайт) или любой порт на этом телефоне. У предпросмотра свои cookie, отдельные от окна OpenCode (на Android 8 он открывается в браузере телефона).
- **Настройки вида** OpenCode сохраняются между запусками.
- **Защита от расходов:** пока приложение работает, оно сверяет расход ключа и при любом росте всё останавливает. Снимается новым входом.
- **Лучше всего подходит** для сайтов и исходного кода приложений Android. Собрать приложение Android на самом телефоне нельзя (нет Android SDK).
- **Подпись:** все версии подписаны одним ключом, отпечаток SHA-256 сертификата: `0B:A8:52:E9:E8:67:EF:A4:9B:E9:68:03:C7:7F:38:03:35:D8:E8:14:34:37:B0:0E:DC:DA:DC:FA:62:A9:69:4B`. Проверка: `apksigner verify --print-certs`, `SHA256SUMS` или `gh attestation verify`.
- Сборка только в CI: `.github/workflows/android-app.yml`, релиз по тегу `android-v*`.

## Командная строка
```
cosmo-coder                           # окно (в Windows оконная программа: Cosmo Coder.exe)
cosmo-coder launch opencode           # запустить OpenCode Desktop через роутер
cosmo-coder launch claude             # запустить Claude Code в терминале через роутер
cosmo-coder status                    # ключ, лимит, расход, состояние защиты
cosmo-coder chain                     # текущая цепочка бесплатных моделей
cosmo-coder key-set                   # сохранить ключ (читается из стандартного ввода)
cosmo-coder router                    # только роутер (для проверки)
```

## Что важно знать до использования
- **Бесплатные провайдеры могут записывать запросы.** Отправляйте только публичное.
- **Лимит ключа не больше $0.5 обязателен.** Программа для кода работает от вашего пользователя и могла бы прочитать ключ из хранилища, поэтому запуск без лимита отклоняется. Роутер добавляет ещё один слой, но не заменяет лимит.
- **Изоляция — это не песочница.** Программа для кода получает свою домашнюю папку и свои настройки, но по абсолютным путям читает то, что доступно вашему пользователю.
- **Предохранитель.** После сессии сверяется расход ключа. Любой рост останавливает всё до ручного разбора.
- **Проверено автором на macOS.** Windows и Linux проходят автоматические проверки в CI (сборка, запуск программы и окна), но живых запусков с реальным входом там не было: сообщайте об ошибках в Issues.
- Не связано с OpenRouter, OpenCode, Anthropic и Google. Названия принадлежат их владельцам.

## Сборка из исходников
Нужен Rust (stable). `cd rust && cargo test` — тесты; `cargo build --release` — программы `cosmo-coder` и `cosmo-coder-gui`. Готовые архивы собирает `python packaging/package_rust.py` (только упаковка; сама сборка на Rust), проверка собранного: `python packaging/smoke_rust.py`.

---

## English summary
Cosmo Coder is a Rust program for Windows, macOS and Linux (plus a preview Android app that runs OpenCode and the router entirely on the phone, with a local site preview) that connects **free OpenRouter models** to OpenCode (or Claude Code) and **switches models automatically** when one stops responding. OpenCode opens in the Cosmo Coder colour theme (a regular theme, nothing in OpenCode is patched). A local router (`free-auto`, 127.0.0.1) accepts OpenAI and Anthropic style requests, uses only free models, fails over on errors and never forwards paid parameters. In OpenCode you can also pick two of OpenCode's own free models (DeepSeek V4.1 Flash Free, Hy4 flash Free; no account, stated by OpenCode as not retained or used for training, free for a limited time). Its other free models are hidden and connecting accounts is disabled, so paid models stay off. A simple window offers one button to sign in with OpenRouter (the new key gets a $0.50 spend limit) and one button to open OpenCode in an isolated environment that never sees the real key. There is also a command line. Free providers may log prompts: send only public data. Isolation is not a sandbox. Tested live by the author on macOS only; Windows and Linux are covered by CI builds and smoke tests. MIT licence.
