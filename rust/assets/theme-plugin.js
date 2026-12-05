// Cosmo Coder: цвета приложения в окне OpenCode Desktop. Только тема: ничего не читает и никуда не ходит.
const { Plugin, Theme } = require("@opencode/plugin/gui")
const theme = __THEME__

// Включает тему один раз. Выбор пользователя в настройках после этого не трогаем.
function select(id) {
  const mark = "cosmo-coder-theme-applied"
  try {
    if (localStorage.getItem(mark)) return
    const values = { "opencode-theme-id": id, "opencode-color-scheme": "dark" }
    for (const [key, value] of Object.entries(values)) localStorage.setItem(key, value)
    localStorage.setItem(mark, "1")
    // окно узнаёт о выборе так же, как о выборе в соседнем окне; тема к этому времени должна успеть зарегистрироваться
    for (const wait of [0, 500, 2000])
      setTimeout(() => {
        for (const [key, newValue] of Object.entries(values))
          if (localStorage.getItem(key) === newValue) window.dispatchEvent(new StorageEvent("storage", { key, newValue }))
      }, wait)
  } catch {}
}

module.exports = Plugin.define({
  setup(ctx) {
    ctx.add(Theme, theme)
    select(`${ctx.id}:${theme.id}`)
  },
})
