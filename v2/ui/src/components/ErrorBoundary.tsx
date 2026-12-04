import { Component } from "react";
import type { ReactNode } from "react";
import { AccentButton, GhostButton, cardStyle } from "./ui";

/**
 * F1：页面级 / 应用级 ErrorBoundary。
 * 任一页面渲染抛错时只崩该页（显示“页面出错 + 重试”，可切到其他页面），
 * 不再白屏整个应用；顶层再兜一层，应用壳本身崩了才显示重载入口。
 * resetKey 变化（切页）时自动复位。
 */

interface ErrorBoundaryProps {
  children: ReactNode;
  /** 切页等场景下变化即复位 */
  resetKey?: string | number;
  /** "page"：重试 + 返回首页；"app"：重新加载应用 */
  variant?: "page" | "app";
  onGoHome?: () => void;
}

interface ErrorBoundaryState {
  error: Error | null;
}

export class ErrorBoundary extends Component<
  ErrorBoundaryProps,
  ErrorBoundaryState
> {
  state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: { componentStack: string }): void {
    console.error("[ErrorBoundary]", error, info.componentStack);
  }

  componentDidUpdate(prevProps: ErrorBoundaryProps): void {
    if (
      prevProps.resetKey !== this.props.resetKey &&
      this.state.error !== null
    ) {
      this.setState({ error: null });
    }
  }

  private retry = (): void => {
    this.setState({ error: null });
  };

  render(): ReactNode {
    const { error } = this.state;
    if (error === null) return this.props.children;
    const { variant = "page", onGoHome } = this.props;
    return (
      <div className="p-5" style={{ ...cardStyle() }}>
        <h2 className="text-base font-semibold">
          {variant === "app" ? "应用出错了" : "页面出错了"}
        </h2>
        <p
          className="mt-2 text-sm"
          style={{ color: "var(--text-secondary)" }}
        >
          {error.message || "渲染时出现未知错误。"}
        </p>
        <div className="mt-4 flex flex-wrap gap-2">
          {variant === "app" ? (
            <AccentButton onClick={() => window.location.reload()}>
              重新加载应用
            </AccentButton>
          ) : (
            <>
              <AccentButton onClick={this.retry}>重试</AccentButton>
              {onGoHome ? (
                <GhostButton onClick={onGoHome}>返回首页</GhostButton>
              ) : null}
            </>
          )}
        </div>
      </div>
    );
  }
}
