import { singleFlight } from "../statusPolling";
import { call } from "./core";

/**
 * NetStatus：与后端 v2-net 的 net_status 1:1（snake_case JSON 键）。
 * 延迟类字段 -1 表示未知；loss_pct 为 -1 时表示未知。
 */
export interface NetStatus {
  connected: boolean;
  reason: string;
  servers_total: number;
  servers_tested: number;
  monitoring: boolean;
  delay_ms: number;
  delay_source: string;
  loss_pct: number;
  remote: string;
  region: string;
  mode: string;
  jitter_ms: number;
  up_pps: number;
  down_pps: number;
  up_kbps: number;
  down_kbps: number;
  peers: number;
  stun_rtt_ms: number;
  via_relay: boolean;
  server_rtt_ms: number;
  server_label: string;
  bars: number;
  ping_status: string;
  tcping_ms: number;
  direction: string;
  speed_tests: string;
  note: string;
  curve: number[];
  recent_matches: MatchSummaryDto[];
  /** 三通道状态：ok / down / unknown（C 组扩展；老后端缺失时为 undefined）。 */
  game_channel?: string;
  github_channel?: string;
  update_source_channel?: string;
}

/** net_status 1s 轮询：不变时复用旧引用，不拖着网络页（155 行目标表）
 * 全量重渲染。曲线只比长度 + 最后一个点（监控每秒追加一点）；最近
 * 对局只比条数 + 首条标识（10s 才刷一次，本就是同一份快照）。 */
export function sameNetStatus(a: NetStatus | null, b: NetStatus): boolean {
  if (!a) return false;
  const curveSame =
    a.curve.length === b.curve.length &&
    (a.curve.length === 0 ||
      a.curve[a.curve.length - 1] === b.curve[b.curve.length - 1]);
  const matchesSame =
    a.recent_matches.length === b.recent_matches.length &&
    a.recent_matches.every(
      (m, i) =>
        m.started_at === b.recent_matches[i].started_at &&
        m.avg_ms === b.recent_matches[i].avg_ms,
    );
  return (
    a.connected === b.connected &&
    a.reason === b.reason &&
    a.servers_total === b.servers_total &&
    a.servers_tested === b.servers_tested &&
    a.monitoring === b.monitoring &&
    a.delay_ms === b.delay_ms &&
    a.delay_source === b.delay_source &&
    a.loss_pct === b.loss_pct &&
    a.remote === b.remote &&
    a.region === b.region &&
    a.mode === b.mode &&
    a.jitter_ms === b.jitter_ms &&
    a.up_pps === b.up_pps &&
    a.down_pps === b.down_pps &&
    a.up_kbps === b.up_kbps &&
    a.down_kbps === b.down_kbps &&
    a.peers === b.peers &&
    a.stun_rtt_ms === b.stun_rtt_ms &&
    a.via_relay === b.via_relay &&
    a.server_rtt_ms === b.server_rtt_ms &&
    a.server_label === b.server_label &&
    a.bars === b.bars &&
    a.ping_status === b.ping_status &&
    a.tcping_ms === b.tcping_ms &&
    a.direction === b.direction &&
    a.speed_tests === b.speed_tests &&
    a.note === b.note &&
    a.game_channel === b.game_channel &&
    a.github_channel === b.github_channel &&
    a.update_source_channel === b.update_source_channel &&
    curveSame &&
    matchesSame
  );
}

export interface MatchSummaryDto {
  started_at: string;
  mode: string;
  remote: string;
  region: string;
  min_ms: number;
  avg_ms: number;
  max_ms: number;
  p95_ms: number;
  jitter_ms: number;
  loss_pct: number;
  samples: number;
  duration_sec: number;
  grade: string;
  bars: number;
  tcping_ms: number;
}

export interface TargetDto {
  id: number;
  label: string;
  kind: string;
  country: string;
  region: string;
  ip: string;
  port: number;
  use_icmp: boolean;
  monitor: boolean;
  last_ms: number;
}

export interface P2pStatus {
  enabled: boolean;
  tcp_enabled: boolean;
  diagnose: string;
  /** 定位到的 eFootball.exe 完整路径（未定位到为 null；W6 游戏本体行用）。 */
  exe_path: string | null;
}

/** 新增目标的输入（label 可空，后端补默认名）。 */
export interface AddTargetInput {
  label: string;
  kind: string;
  ip: string;
  port: number;
  use_icmp: boolean;
}

export const netStatus = singleFlight(() => call<NetStatus>("net_status"));

/** 打开游戏内延迟悬浮窗（贴着游戏画面右上角，边打边看）。 */
export async function overlayOpen(): Promise<string> {
  return call<string>("overlay_open");
}

/** 关闭游戏内延迟悬浮窗。 */
export async function overlayClose(): Promise<void> {
  return call<void>("overlay_close");
}

/** 悬浮窗当前是否开着。 */
export async function overlayStatus(): Promise<boolean> {
  return call<boolean>("overlay_status");
}

export async function netMeasureAll(): Promise<{ id: number; ms: number }[]> {
  return call<{ id: number; ms: number }[]>("net_measure_all");
}

export async function netTargets(): Promise<TargetDto[]> {
  return call<TargetDto[]>("net_targets");
}

export async function netAddTarget(input: AddTargetInput): Promise<TargetDto> {
  return call<TargetDto>("net_add_target", { input });
}

export async function netRemoveTarget(id: number): Promise<void> {
  return call<void>("net_remove_target", { id });
}

export async function netSetMonitor(id: number, on: boolean): Promise<void> {
  return call<void>("net_set_monitor", { id, on });
}

export async function netStartMonitor(csv: boolean): Promise<void> {
  return call<void>("net_start_monitor", { csv });
}

export async function netStopMonitor(): Promise<void> {
  return call<void>("net_stop_monitor");
}

export async function netRecentMatches(): Promise<MatchSummaryDto[]> {
  return call<MatchSummaryDto[]>("net_recent_matches");
}

export async function netP2pStatus(): Promise<P2pStatus> {
  return call<P2pStatus>("net_p2p_status");
}

export async function netP2pEnable(
  exePath: string,
  tcpToo: boolean,
): Promise<string> {
  return call<string>("net_p2p_enable", { exe_path: exePath, tcp_too: tcpToo });
}

export async function netP2pDisable(): Promise<string> {
  return call<string>("net_p2p_disable");
}

export async function netMeasureCancel(): Promise<void> {
  return call<void>("net_measure_cancel");
}

/** FastGithub 应用/校验结果（`fastgithub_apply` / `fastgithub_verify`）。 */
export interface FastGithubResult {
  ok: boolean;
  count: number;
  notes: string[];
}

/** 一键加速：测速内核 21 个域名并写入 hosts 标记段。 */
export async function fastgithubApply(): Promise<FastGithubResult> {
  return call<FastGithubResult>("fastgithub_apply");
}

/** 校验修复：逐个关键域名真实验收，失效的换 IP 或摘掉。 */
export async function fastgithubVerify(): Promise<FastGithubResult> {
  return call<FastGithubResult>("fastgithub_verify");
}

/** 还原 hosts：清除 FastGithub 标记段并刷新 DNS。 */
export async function fastgithubRestore(): Promise<string> {
  return call<string>("fastgithub_restore");
}

/** 当前标记段：域名→IP 的 map（空 = 未应用）。 */
export async function fastgithubStatus(): Promise<Record<string, string>> {
  return call<Record<string, string>>("fastgithub_status");
}

/** 域名测速结果行（D5）。 */
export interface GithubHostResult {
  domain: string;
  ip: string | null;
  latency_ms: number | null;
  status: string;
}

/** 域名测速：DNS + TCP 443；`probe` 为真时追加 HTTPS 复验（只测速不改 hosts）。 */
export async function measureGithubHosts(
  domains: string[],
  probe: boolean,
): Promise<GithubHostResult[]> {
  return call<GithubHostResult[]>("measure_github_hosts", { domains, probe });
}

/** 取消正在进行的域名测速。 */
export async function measureGithubHostsCancel(): Promise<void> {
  return call<void>("measure_github_hosts_cancel");
}
