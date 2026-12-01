// Точка входа серверной части OpenCode для Android. Копируется в packages/cli/src при сборке; код OpenCode не меняется.
// Делает то же, что команда `opencode serve`, но не подключает терминальный интерфейс и остальные команды.
import { NodeRuntime } from "@effect/platform-node"
import { ServerProcess } from "./server-process"

NodeRuntime.runMain(
  ServerProcess.run({
    mode: "default",
    hostname: process.env.SW_HOST ?? "127.0.0.1",
    port: process.env.SW_PORT ? Number(process.env.SW_PORT) : undefined,
  }),
)
