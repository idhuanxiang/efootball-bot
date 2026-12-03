using System.Windows;

namespace EfootballBot.Core.UI;

/// <summary>
/// #6 返工：减弱动态的安全门控（只覆盖 VSM 过渡）。
///
/// 上一轮的动态资源时长 + 轮询同步方案已证实不安全并全部撤掉：
/// 模板密封时要冻结 Storyboard 树，而 Freezable 一旦有属性由 DynamicResource 设置就无法冻结，
/// 首渲染即抛 InvalidOperationException；且 DynamicResource 在冻结时只求值一次、之后也不更新。
///
/// 本类是唯一安全的模板侧门控：只重写 <see cref="VisualStateManager.GoToStateCore"/>，
/// 当 <see cref="MotionGate.AnimationsEnabled"/> 为 false 时强制 <c>useTransitions: false</c>
/// （状态直接落到终值，不播过渡），否则原样委托给 base。其余一切（状态查找、Storyboard
/// 启停、终态应用）都由基类完成，本类不碰。
///
/// 覆盖范围：全应用唯一用到 VSM 过渡的是 Themes/Controls.xaml 默认 CheckBox 模板的
/// CheckStates 组（滑块左右滑动）；该样式以共享实例 <c>ReducedMotionVSM</c> 挂载本类。
/// Trigger.EnterActions / EventTrigger 里的 BeginStoryboard（按钮回弹、导航高亮、行悬停
/// 淡入、滚动条淡入淡出等）不走 VSM，没有最小安全改动能接门控，减弱动态时照常播放。
/// </summary>
public sealed class ReducedMotionVisualStateManager : VisualStateManager
{
    protected override bool GoToStateCore(
        FrameworkElement control,
        FrameworkElement? stateGroupsRoot,
        string stateName,
        VisualStateGroup? group,
        VisualState? state,
        bool useTransitions)
    {
        if (!MotionGate.AnimationsEnabled)
            useTransitions = false;
        return base.GoToStateCore(control, stateGroupsRoot, stateName, group, state, useTransitions);
    }
}
