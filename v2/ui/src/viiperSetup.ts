export const VIIPER_SETUP_EVENT = "viiper-setup-required";

export interface ViiperSetupPrompt {
  kind: "driver" | "service";
  message: string;
}

/** Only the backend start gate emits this tagged error. Ordinary setup/status
 * polling, unrelated game errors and the default XInputProxy never prompt. */
export function viiperSetupIssue(error: unknown): ViiperSetupPrompt | null {
  const text = error instanceof Error ? error.message : String(error);
  const match = /^\[VIIPER_SETUP:(driver|service)\]\s+(.+)$/s.exec(text);
  if (!match) return null;
  return { kind: match[1] as ViiperSetupPrompt["kind"], message: match[2] };
}

export function shouldShowViiperSetup(command: string, error: unknown): ViiperSetupPrompt | null {
  if (!["bot_start", "bot_switch_scenario", "test_swap"].includes(command)) return null;
  return viiperSetupIssue(error);
}
