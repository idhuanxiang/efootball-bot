// Mirrored from Core/Vision/OcrRecognizer.cs for the linked C OCR lexicon.
namespace EfootballBot.Core.Vision;

public static class OcrText
{
    private static readonly (string Wrong, string Right)[] PhraseReplacements =
    {
        ("北赛", "比赛"),
        ("黄幅设置", "横幅设置"),
        ("结引", "结束"),
        ("设量", "设置"),
        ("强力种断", "强力抢断"),
        ("强力抢斯", "强力抢断"),
        ("环间", "期间"),
    };

    public static string Norm(string s)
    {
        if (string.IsNullOrEmpty(s)) return "";
        var sb = new global::System.Text.StringBuilder(s.Length);
        foreach (char ch in s.Normalize(global::System.Text.NormalizationForm.FormKC))
        {
            if (char.IsWhiteSpace(ch)) continue;
            if (char.IsPunctuation(ch) || char.IsSymbol(ch)) continue;
            sb.Append(NormalizeChar(ch));
        }
        string normalized = sb.ToString();
        foreach (var (wrong, right) in PhraseReplacements)
        {
            if (normalized.Contains(wrong, StringComparison.Ordinal))
                normalized = normalized.Replace(wrong, right, StringComparison.Ordinal);
        }
        return normalized;
    }

    private static char NormalizeChar(char ch) => ch switch
    {
        '賽' => '赛', '歷' => '历', '階' => '阶', '組' => '组', '別' => '别',
        '聯' => '联', '確' => '确', '認' => '认', '繼' => '继', '續' => '续',
        '勝' => '胜', '負' => '负', '積' => '积', '獎' => '奖', '勵' => '励',
        '開' => '开', '結' => '结', '進' => '进', '選' => '选', '設' => '设',
        '項' => '项', '頂' => '顶', '級' => '级', '員' => '员', '傳' => '传', '對' => '对',
        '戰' => '战', '點' => '点', '擊' => '击', '過' => '过', '畫' => '画',
        '試' => '试', '練' => '练', '訓' => '训', '動' => '动', '報' => '报',
        '領' => '领', '經' => '经', '驗' => '验', '關' => '关', '閉' => '闭',
        '準' => '准', '備' => '备',
        _ => ch,
    };
}
