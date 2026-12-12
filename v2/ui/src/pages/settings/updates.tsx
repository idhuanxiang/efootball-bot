import { Toggle } from "../../components/ui";
import type { RowDef } from "./helpers";

export const updatesRows: RowDef[] = [
  // ---- 更新（已有） ----
  {
    id: "update-startup",
    section: "更新",
    title: "启动时自动检查更新",
    desc: "启动时自动检查新版本。",
    keywords: "更新 检查 启动 update",
    paths: ["Update.CheckOnStartup"],
    render: (d, p) => (
      <Toggle
        label="启动时自动检查更新"
        checked={d.Update?.CheckOnStartup ?? true}
        onChange={(v) =>
          p((c) => {
            c.Update = { ...(c.Update ?? {}), CheckOnStartup: v };
          })
        }
      />
    ),
  },
  {
    id: "update-prerelease",
    section: "更新",
    title: "包含测试版（pre-release）",
    desc: "检查更新时使用 pre-release tag。",
    keywords: "更新 预发布 prerelease beta",
    paths: ["Update.IncludePrerelease"],
    render: (d, p) => (
      <Toggle
        label="包含测试版（pre-release）"
        checked={d.Update?.IncludePrerelease ?? false}
        onChange={(v) =>
          p((c) => {
            c.Update = { ...(c.Update ?? {}), IncludePrerelease: v };
          })
        }
      />
    ),
  },
  {
    id: "update-auto",
    section: "更新",
    title: "发现更新后自动下载安装",
    desc: "发现新版本后自动下载并安装，无需手动点更新。",
    keywords: "更新 自动 下载 安装 auto",
    paths: ["Update.AutoDownloadInstall"],
    render: (d, p) => (
      <Toggle
        label="发现更新后自动下载安装"
        checked={d.Update?.AutoDownloadInstall ?? false}
        onChange={(v) =>
          p((c) => {
            c.Update = { ...(c.Update ?? {}), AutoDownloadInstall: v };
          })
        }
      />
    ),
  },
];
