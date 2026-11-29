using EfootballBot.Core.Bot;
using EfootballBot.Core.Vision;
using Xunit;

namespace EfootballBot.Tests;

/// <summary>
/// 2026-11-29 实机：桌面复制把挂机软件自己的窗口拍进帧里，OCR 读到的「球员满级 0」
/// 「关闭预览」被当成游戏画面，满级计数一场误报 5 次、还把桌面截图写进 data\samples。
/// 这里固化判据：≥2 条软件专有控件文案才算自身界面，单条/游戏页文案一律放行。
/// </summary>
public class OwnWindowGuardTests
{
    private static OcrResult Ocr(params string[] texts)
    {
        var words = texts.Select((t, i) => new OcrWord(t, 0.05 + i * 0.02, 0.10, 0.015, 0.008)).ToList();
        return new OcrResult(words, 1280, 720);
    }

    [Fact]
    public void 两条软件控件文案_判为自身界面()
    {
        var ocr = Ocr("关闭预览", "运行设置", "球员满级", "0", "挂机时静音游戏");
        Assert.True(OwnWindowGuard.LooksLikeOwnGui(ocr));
    }

    [Fact]
    public void 只有一条软件控件文案_不判自身界面()
    {
        // 半遮挡/误识别时可能只漏进去一条；宁可继续跑也不误暂停。
        var ocr = Ocr("关闭预览", "我的联赛", "前往比赛", "组别1");
        Assert.False(OwnWindowGuard.LooksLikeOwnGui(ocr));
    }

    [Fact]
    public void 正常游戏页面_不判自身界面()
    {
        var ocr = Ocr("我的联赛", "组别1", "前往比赛", "当前排名", "72:52", "换人");
        Assert.False(OwnWindowGuard.LooksLikeOwnGui(ocr));
    }

    [Fact]
    public void 空帧_不判自身界面()
    {
        Assert.False(OwnWindowGuard.LooksLikeOwnGui(OcrResult.Empty));
        Assert.False(OwnWindowGuard.LooksLikeOwnGui(null));
    }
}
