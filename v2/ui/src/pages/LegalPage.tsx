import type { ReactNode } from "react";
import { Card, Muted, PageContainer, SectionTitle } from "../components/ui";

/**
 * K2 法律与隐私页：纯前端静态页（内容与 C# LegalPage.xaml 同源，
 * 与仓库根目录 DISCLAIMER.md 同源）。不联网、不读取用户数据。
 * 最后更新：2026-12-04。
 */
/** L3/L4：`Block` 支持富文本/高亮片段（children 为 ReactNode），
 * 关键句用 `var(--warn)` 加粗——原版全页唯一的强调句。 */
function Block({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div
      className="rounded-xl p-4"
      style={{ background: "var(--side-left)", border: "1px solid var(--border)" }}
    >
      <div className="text-sm font-semibold">{title}</div>
      <p className="mt-1.5 text-sm leading-6" style={{ color: "var(--text-secondary)" }}>
        {children}
      </p>
    </div>
  );
}

export default function LegalPage() {
  return (
    <PageContainer maxWidth={760}>
      <Card>
        <SectionTitle>法律与隐私</SectionTitle>
        <Muted>使用条款、数据说明与第三方许可。最后更新：2026-12-14。</Muted>
      </Card>

      <Card>
        <SectionTitle>使用条款与免责声明</SectionTitle>
        <div className="mt-3 flex flex-col gap-3">
          <Block title="非官方产品">
            本项目由个人开发者 Henry 独立维护，与 KONAMI、eFootball 官方及任何地区的游戏代理运营方没有隶属、合作、授权或背书关系；相关名称与标识的商标、著作权归各自权利人所有。
          </Block>
          <Block title="封号风险（请务必读完）">
            本项目通过屏幕识别与模拟输入自动操作游戏客户端，这类行为可能违反游戏的用户协议。使用本项目存在账号被警告、封禁、数据被清除的风险，
            <span style={{ color: "var(--warn)" }} className="font-semibold">
              后果由使用者自行承担，作者不提供申诉协助或补偿
            </span>
            。请勿在主账号、付费账号或你无法承受损失的账号上使用。
          </Block>
          <Block title="免费与禁止转售">
            本项目无偿免费，不含付费功能、激活码或会员制。禁止二次售卖、付费分发、以本项目招揽付费代练或代打、未经授权用于商业用途，或打包进收费产品；也禁止篡改或移除作者信息后重新发布。
          </Block>
          <Block title="无担保与责任限制">
            本项目按「现状」提供，不附带任何明示或暗示的担保。在适用法律允许的最大范围内，作者不对因使用或无法使用本项目产生的账号损失、虚拟财产损失、数据丢失、设备故障、第三方索赔或利润损失承担责任。
          </Block>
        </div>
      </Card>

      <Card>
        <SectionTitle>数据与隐私</SectionTitle>
        <div className="mt-3 flex flex-col gap-3">
          <Block title="本地保存">
            配置、日志、截图与训练帧保存在程序目录的{" "}
            <span className="font-semibold">data\</span>{" "}
            下，不上传到作者服务器。
          </Block>
          <Block title="无遥测">
            程序不含统计或遥测上报；作者不收集、不经手任何使用者数据。
          </Block>
          <Block title="可选功能的数据流向">
            Webhook 推送、局域网监控页、更新检查与 GitHub 加速均为可选功能，数据流向由你的配置决定。
          </Block>
          <Block title="反馈包">
            反馈包在本机生成，包含运行日志、导航记录、环境信息和补充说明。普通诊断包含脱敏配置。本机生成反馈或手动停止时可选择附上未经遮挡的游戏窗口画面，最多 8 张并按包体积筛选。远程生成的诊断包不附图。程序不会自动上传，也不会打包原始内存转储。分享前请检查个人信息。
          </Block>
          <Block title="系统权限">
            程序需以管理员身份运行（游戏本身提权运行，否则模拟输入会被系统拦截），会读取游戏窗口画面、模拟键盘与手柄输入；修改 Windows 防火墙规则与 hosts 文件等网络功能默认关闭，需手动开启，并提供一键还原。
          </Block>
        </div>
      </Card>

      <Card>
        <SectionTitle>第三方组件与许可</SectionTitle>
        <div className="mt-3 flex flex-col gap-3">
          <Block title="开源组件">
            本项目使用 Tauri、React、ONNX Runtime、PP-OCR、YOLO、VIIPER 等开源组件与模型。其版权与许可归各自项目所有，遵循原始许可协议，完整许可见各上游仓库。
          </Block>
          <Block title="游戏本体">
            本项目不提供、不分发、不修改游戏本体及其资源文件；VIIPER 原版独立服务随正式版内置（GPL-3.0，随包附许可及对应源码链接），签名 USB/IP 驱动单独提供官方下载及 R2 镜像（BSD-2-Clause），程序只通过本机 TCP 协议连接。
          </Block>
          <Block title="合规使用">
            如果你的所在地法律不允许本项目的部分功能（例如修改防火墙规则），请勿启用该功能；合规使用是使用者的责任。
          </Block>
        </div>
      </Card>

      <Card>
        <SectionTitle>条款变更与联系方式</SectionTitle>
        <div className="mt-3 flex flex-col gap-3">
          <Block title="条款变更">
            作者可随时更新本页条款，更新后随版本一并发布，不另行单独通知；继续使用即视为接受更新后的内容。完整文本随仓库 DISCLAIMER.md 发布。
          </Block>
          <Block title="问题与反馈">
            github.com/idhuanxiang/efootball-bot/issues
          </Block>
          <p className="text-xs" style={{ color: "var(--text-muted)" }}>
            本页为风险披露与使用说明，不构成法律意见。
          </p>
        </div>
      </Card>
    </PageContainer>
  );
}
