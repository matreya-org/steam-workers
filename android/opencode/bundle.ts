// Сборка серверной части OpenCode для Bun на Android. Копируется в packages/cli/script при сборке в CI.
// Исходники OpenCode не правятся: мы подставляем встроенный веб-интерфейс и заглушки нативных модулей, как их собственный build.ts.
import { mkdir, writeFile } from "node:fs/promises"
import path from "node:path"
import type { BunPlugin } from "bun"
import { buildAppArchive } from "./app-assets"

const VERSION = process.env.SW_OC_VERSION ?? "2.4.3"
const out = path.resolve(process.env.SW_OUT ?? "../../../ocout")
await mkdir(out, { recursive: true })

process.env.OPENCODE_CHANNEL = "stable"
const archive = await buildAppArchive("stable", VERSION)
await writeFile(path.join(out, "app-archive.bin"), archive)
console.log(`web UI archive: ${archive.length} bytes`)

const appAssets: BunPlugin = {
  name: "sw-app-assets",
  setup(build) {
    build.onResolve({ filter: /^virtual:opencode-app-assets$/ }, () => ({ path: "sw-app-assets", namespace: "sw" }))
    build.onLoad({ filter: /^sw-app-assets$/, namespace: "sw" }, () => ({
      loader: "js",
      // Архив лежит рядом с собранным файлом
      contents: `import { readFileSync } from "node:fs"
export default () => readFileSync(new URL("./app-archive.bin", import.meta.url))`,
    }))
  },
}
const natives: BunPlugin = {
  name: "sw-native-stubs",
  setup(build) {
    // Статические импорты модулей, которых на Android нет: заглушки, бросающие исключение при вызове (вызывающий код его ловит)
    build.onResolve({ filter: /^@parcel\/watcher\/wrapper\.js$/ }, () => ({ path: "sw-parcel-wrapper", namespace: "sw" }))
    build.onLoad({ filter: /^sw-parcel-wrapper$/, namespace: "sw" }, () => ({
      contents: `export function createWrapper() { throw new Error("@parcel/watcher is not available on Android") }`,
      loader: "js",
    }))
    build.onResolve({ filter: /^@ff-labs\/fff-bun$/ }, () => ({ path: "sw-fff", namespace: "sw" }))
    build.onLoad({ filter: /^sw-fff$/, namespace: "sw" }, () => ({
      contents: `export const FileFinder = { create() { throw new Error("fff is not available on Android") } }`,
      loader: "js",
    }))
    build.onLoad({ filter: /filesystem[/\\]watcher-binding\.ts$/ }, () => ({
      contents: `export default () => { throw new Error("file watcher is not available on Android") }`,
      loader: "js",
    }))
    build.onLoad({ filter: /machine[/\\]iroh-binding\.ts$/ }, () => ({ contents: `export default async () => undefined`, loader: "js" }))
    // Bun теряет `export * from "ws"` в этом модуле (то же делает build.ts OpenCode): перечисляем имена явно
    build.onLoad({ filter: /platform-node-shared[/\\]dist[/\\]NodeWS\.js$/ }, () => ({
      contents: 'export { createWebSocketStream, extension, Receiver, Sender, subprotocol, WebSocket, WebSocketServer } from "ws"',
      loader: "js",
    }))
    build.onLoad({ filter: /persistent-pty[/\\]pty-binding\.ts$/ }, () => ({ contents: `export default undefined`, loader: "js" }))
  },
}

const result = await Bun.build({
  entrypoints: [path.resolve(import.meta.dirname, "../src/steamworkers-entry.ts")],
  outdir: out,
  target: "bun",
  format: "esm",
  tsconfig: path.resolve(import.meta.dirname, "../tsconfig.json"),
  plugins: [appAssets, natives],
  external: ["node-gyp", "@opentui/*", "@yuuang/*", "@opentunnel/*", "@lydell/*", "@opencode/pty"],
  define: {
    OPENCODE_VERSION: `'${VERSION}'`,
    OPENCODE_CLI_NAME: "'opencode'",
    OPENCODE_CHANNEL: "'stable'",
    OPENCODE_ARTIFACT: "'cli'",
    OPENCODE_LIBC: "undefined",
    FFF_LIBC: "undefined",
  },
})
if (!result.success) {
  for (const log of result.logs) console.error(log)
  process.exit(1)
}
for (const o of result.outputs) console.log("output:", o.path, o.size)
