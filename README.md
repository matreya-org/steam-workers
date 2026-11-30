# Steam Workers — воркеры-исследователи на бесплатных моделях

*English summary below.*

Небольшая программа без зависимостей (только стандартная библиотека Python 3.9+). Что она делает:

- **Воркер** — именованный исследователь с ролью и папкой публичных материалов. Отвечает на вопросы бесплатными моделями OpenRouter (`:free`),
  при отказе переключается на запасные модели, помечает, какие утверждения подтверждены вашим текстом, а какие взяты «из памяти» модели.
  Он не ищет в сети и не пишет код.
- **MCP-инструмент.** Воркер подключается к OpenCode, Claude Code (с плагином EGM) и Antigravity как инструмент `ask_<имя>`.
- **Двигатели.** Запуск OpenCode и Claude Code на бесплатных моделях OpenRouter или на локальной LM Studio, в изолированной среде.
- **Стимпанк-лаунчер.** Локальная страница с манометрами расхода, лампами предохранителей и кнопками.

## Быстрый старт
1. Нужен Python 3.9 или новее. Для агентов: [OpenCode](https://opencode.ai) и/или [Claude Code](https://claude.com/claude-code); для режима LM Studio: [LM Studio](https://lmstudio.ai).
2. Создайте ключ на https://openrouter.ai/settings/keys **с лимитом расходов не больше $0.5** (деньги на счёт класть не нужно).
3. Запустите: `python start.py` (macOS: двойной щелчок по `start.command`, Windows: `start.bat`, Linux: `./start.sh`).
4. В сейфе на странице вставьте ключ. Лучше поставить `pip install keyring`: тогда ключ хранится в системном хранилище
   (Связка ключей macOS, Диспетчер учётных данных Windows, Secret Service в Linux). Без keyring на macOS используется `security`,
   на Windows и Linux ключ лежит в файле `~/.steam-workers/key` с правами владельца: это слабее.

Данные (состояние, отчёты, воркеры, материалы) лежат в `~/.steam-workers/` (переменная `STEAMWORKERS_HOME` меняет путь), в репозиторий ничего не пишется.

## Что важно знать до использования
- **Бесплатные провайдеры могут записывать запросы.** В воркеры и агенты на OpenRouter отправляйте только публичное. Охрана воркера
  (шаблоны ключей, номера карт, e-mail, ваш `blocklist.txt`) работает по шаблонам и не даёт гарантий.
- **Агент видит ключ в своём окружении.** Поэтому лаунчер запускает агентов через OpenRouter, только если у ключа лимит расходов не больше $0.5.
- **Изоляция агента — это не песочница.** Агент получает свою домашнюю папку и свои конфигурации, личные правила и файлы пользователя
  ему не подсовываются, но по абсолютным путям он может читать то, что доступно вашему пользователю. Разрешения давайте осознанно.
- **Предохранитель.** После каждой задачи сравнивается расход ключа. Любой рост ставит остановку до ручного разбора (`state.json`).
- **Ответы воркера — недоверенный текст.** Факты проверяйте по первоисточнику; свежие факты воркер не знает.
- **Проверено автором только на macOS.** Для Windows и Linux есть самопроверка (`python start.py selftest`), CI на трёх ОС, но живых запусков не было:
  сообщайте об ошибках в Issues.
- Не связано с OpenRouter, OpenCode, Anthropic, Google и LM Studio. Названия принадлежат их владельцам.

## Команды
```
python start.py                      # страница-лаунчер
python start.py ask "вопрос" [--worker имя] [--cross]
python start.py status
python start.py selftest             # без сети и без ключа
```

## Чем это не является
Не замена поиску в сети и не гарантия точности: на экспериментах автора воркер уверенно путал детали цепочек фактов
(ошибка в номерах RFC при уверенности 0,9). Он хорош как честный читатель приложенных текстов и как критик.

---

## English summary
Steam Workers is a dependency-free Python 3.9+ tool: named research workers on free OpenRouter models (`:free`) with a fallback chain, exposed as
MCP tools (`ask_<name>`) to OpenCode, Claude Code (with the EGM plugin) and Antigravity, plus launchers that run OpenCode / Claude Code on free models or on local LM Studio
in an isolated environment, behind a steampunk local web page. Create an OpenRouter key with a spend limit of at most $0.5, run `python start.py`, paste the key into the vault.
Free providers may log prompts: send only public data. Agent isolation is not a sandbox. Tested by the author on macOS only; Windows and Linux are covered by a self-test and CI, not by live runs. MIT licence.
