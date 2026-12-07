using System.Windows.Markup;

namespace EfootballBot.Core.UI;

/// <summary>主题预览使用被预览主题的固定画刷，不随当前选中的主题变化。</summary>
public sealed class ThemePreviewBrushExtension(string theme, string token) : MarkupExtension
{
    public override object ProvideValue(IServiceProvider serviceProvider) => ThemeManager.GetBrush(theme, token);
}
