using EfootballBot.Core.Vision;

namespace EfootballBot.Core.Bot;

/// <summary>
/// 认出「这一帧拍到的其实是挂机软件自己的窗口」。
///
/// 为什么需要：桌面复制（DXGI）拍的是整屏，游戏窗口一旦被本软件界面或聊天窗口盖住，
/// 帧里就只剩别人的界面。此时 OCR 读到的是「关闭预览 / 运行设置 / 累计满级」这类软件自己的
/// 控件文字，分类器却照样把它判成 InMatch / LeaguePage / HasConfirm —— 现场表现是挂机在
/// 无关界面上连按 A、把满级计数刷到 5、还把桌面截图当样本写进 data\samples（2026-11-29 实机：
/// 一场里误报满级 5 次、known\MatchHub 里混进 1 帧软件界面）。
///
/// 判据用只可能出现在本软件 GUI 上的控件文案，命中 ≥2 条才算，避免游戏页偶发误伤。
/// </summary>
internal static class OwnWindowGuard
{
    /// <summary>只属于挂机软件自身界面的控件文案（游戏任何页面都不会出现）。</summary>
    private static readonly string[] Markers =
    {
        "关闭预览", "实时画面", "运行设置", "运行日志",
        "挂机时静音游戏", "只打关键比赛", "完成场次停止", "关键比赛停止",
    };

    /// <summary>帧的 OCR 是否读到了 ≥2 条本软件界面专有文案。</summary>
    public static bool LooksLikeOwnGui(OcrResult? ocr)
    {
        if (ocr is null || ocr.Words.Count == 0) return false;
        int hits = 0;
        foreach (string marker in Markers)
        {
            if (!ocr.ContainsJoined(marker)) continue;
            if (++hits >= 2) return true;
        }
        return false;
    }
}
