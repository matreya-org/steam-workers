// Белый список: из провайдера opencode остаются только модели, для которых OpenCode заявляет,
// что запросы не хранятся и не идут на обучение (https://opencode.ai/docs/console/models, проверено 05.12.2026).
// Один файл для компьютера (вшит в программу) и для Android (копируется в assets при сборке).
const ALLOW = new Set(["deepseek-v4.1-flash-free", "hy4-flash-free"])

export default {
  id: "steamworkers.free-allowlist",
  async setup(ctx) {
    await ctx.model.transform((models) => {
      for (const m of models.list("opencode")) {
        if (!ALLOW.has(m.id)) models.update("opencode", m.id, (d) => { d.enabled = false })
      }
    })
  },
}
