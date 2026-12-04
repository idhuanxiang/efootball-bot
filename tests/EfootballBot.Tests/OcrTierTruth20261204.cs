using System.Text;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Vision;
using Xunit;
using Xunit.Abstractions;

namespace EfootballBot.Tests;

// 离线真值对照（2026-12-04）：Tiny（界面默认）vs Small vs Teacher（可选 v6 medium）。
// 目的不是再挑模型，而是回答「Tiny 当默认会不会读错」：
//   · 12 个关键词帧看命中是否掉；
//   · 全部真机帧看 Tiny 相对 Teacher/Small 的字符错误率（CER）与逐帧差异。
// Teacher 模型放 tools/ocr_candidates_20261028/v6_medium_det.onnx + v6_medium_rec.onnx
// （或 EFOOTBALL_OCR_TEACHER_DIR 指定目录）；缺失时退化为「Tiny vs Small」，仍然可用。
// 训练/评测资产不进产品；本用例默认跳过，需显式 EFOOTBALL_OCR_TIER_TRUTH=1 才跑。
[Trait("Category", "Diagnostic")]
public class OcrTierTruth20261204
{
    private readonly ITestOutputHelper _out;
    public OcrTierTruth20261204(ITestOutputHelper output) => _out = output;

    private static string TestDir => Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "TestData");

    /// <summary>与前三批横评一致的 12 帧，保证跨批次可比。</summary>
    private static readonly (string File, string Keyword)[] KeywordFrames =
    {
        ("difficulty_new_ui.png", "选择赛事等级"),
        ("difficulty_2.png", "选择赛事等级"),
        ("keymatch_p1.png", "关键比赛"),
        ("keymatch_p3.png", "关键比赛"),
        ("matchhub_user_1.png", "我的联赛"),
        ("match_start_page.png", "下一步"),
        ("myleague_exp_result_page.png", "查看经验值"),
        ("itempage_inuse_1.png", "使用的物品"),
        ("next_season.png", "下个赛季"),
        ("fulltime_user_1.png", "下一步"),
        ("home_nav_cursor.png", "前往比赛"),
        ("focus_state_2.png", "赛程表"),
    };

    [Fact]
    public void Tiny_Default_Does_Not_Regress_On_Real_Frames()
    {
        if (Environment.GetEnvironmentVariable("EFOOTBALL_OCR_TIER_TRUTH") != "1")
        {
            _out.WriteLine("（设置 EFOOTBALL_OCR_TIER_TRUTH=1 后运行；默认跳过，避免常规测试变慢）");
            return;
        }

        var frames = Directory.EnumerateFiles(TestDir, "*.*", SearchOption.AllDirectories)
            .Where(f => f.EndsWith(".png", StringComparison.OrdinalIgnoreCase)
                     || f.EndsWith(".jpg", StringComparison.OrdinalIgnoreCase))
            .OrderBy(f => f, StringComparer.OrdinalIgnoreCase)
            .ToArray();
        Assert.NotEmpty(frames);

        using var tiny = new OcrRecognizer(OcrEngineKind.SimdPaddle, tier: OcrModelTier.Tiny);
        using var small = new OcrRecognizer(OcrEngineKind.SimdPaddle, tier: OcrModelTier.Small);
        var teacher = TryLoadTeacher();

        _out.WriteLine($"帧数 {frames.Length}；Teacher：{(teacher is null ? "缺失（退化为 Tiny vs Small）" : "v6 medium")}");
        _out.WriteLine("");
        _out.WriteLine("| 档位 | 关键词命中 | 平均耗时/帧 | 最慢帧 |");
        _out.WriteLine("|---|---|---|---|");

        var rows = new List<Row>();
        foreach (var (name, ocr) in new[]
                 {
                     ("tiny", tiny),
                     ("small", small),
                 })
        {
            var row = RunTier(name, ocr, frames);
            rows.Add(row);
            _out.WriteLine($"| {row.Name} | {row.Hits}/{KeywordFrames.Length} | {row.AvgMs:F0} ms | {row.MaxMs:F0} ms |");
            foreach (var miss in row.Misses)
                _out.WriteLine($"  - 漏：{miss}");
        }

        if (teacher is not null)
            foreach (string file in frames)
                teacher.Texts[file] = Normalize(teacher.Run(LoadFrame(file)));

        _out.WriteLine("");
        _out.WriteLine("## 字符错误率（CER，越低越接近参考）");
        _out.WriteLine("| 档位 | 参考 | CER | 差异最大的帧 |");
        _out.WriteLine("|---|---|---|---|");
        foreach (var row in rows)
        {
            if (teacher is null)
            {
                // Teacher 缺失：以 Small 为参考，只量化 Tiny 的偏移
                if (row.Name == "small") continue;
                double cer = MeanCer(row, rows[1]);
                _out.WriteLine($"| {row.Name} | small | {cer:P2} | {Worst(row, rows[1])} |");
            }
            else
            {
                double cer = MeanCer(row, teacher.Texts);
                _out.WriteLine($"| {row.Name} | v6 medium | {cer:P2} | {Worst(row, teacher.Texts)} |");
            }
        }

        string report = Path.Combine(FindCandidatesDir() ?? Path.GetTempPath(), "ocr_tier_truth_20261204.txt");
        File.WriteAllText(report, BuildReport(rows, teacher), new UTF8Encoding(false));
        _out.WriteLine("");
        _out.WriteLine($"（逐帧明细已写入 {report}）");

        teacher?.Dispose();

        // 硬门槛：Tiny 的关键词命中不得低于 Small；命中相同则允许 CER 存在差异（供人工判断）
        Assert.True(rows[0].Hits >= rows[1].Hits,
            $"Tiny 关键词命中 {rows[0].Hits} 低于 Small {rows[1].Hits}：{string.Join("；", rows[0].Misses)}");
    }

    // —— 单档执行：每帧词序列 + 耗时 + 关键词命中 ——

    private Row RunTier(string name, OcrRecognizer ocr, string[] frames)
    {
        var row = new Row(name);
        foreach (string file in frames)
        {
            var frame = LoadFrame(file);
            var sw = System.Diagnostics.Stopwatch.StartNew();
            OcrResult res;
            try
            {
                res = TestOcr.Run(ocr, frame);
            }
            catch (Exception ex)
            {
                row.Failures.Add($"{Path.GetFileName(file)}: {ex.GetType().Name}: {ex.Message}");
                continue;
            }
            sw.Stop();

            string text = Normalize(res);
            row.Texts[file] = text;
            row.Ms[file] = sw.Elapsed.TotalMilliseconds;

            string fileName = Path.GetFileName(file);
            foreach (var kf in KeywordFrames)
            {
                if (!kf.File.Equals(fileName, StringComparison.OrdinalIgnoreCase)) continue;
                if (!res.ContainsJoined(kf.Keyword))
                    row.Misses.Add($"{kf.File}（{kf.Keyword}）");
                break;
            }
        }
        row.Hits = KeywordFrames.Length - row.Misses.Count;
        return row;
    }

    private static FrameData LoadFrame(string file)
    {
        var data = TestFrameLoader.LoadPngBgra(file, out int w, out int h);
        return new FrameData(data, w, h, 0);
    }

    /// <summary>按纵向再横向排序后拼成一段文本，去掉空白，保证不同引擎的顺序差异不影响 CER。</summary>
    private static string Normalize(OcrResult res)
    {
        var words = res.Words
            .OrderBy(w => Math.Round(w.Y, 2))
            .ThenBy(w => w.X)
            .Select(w => w.Text.Trim())
            .Where(t => t.Length > 0);
        return string.Join("", words).Replace(" ", "").Replace("\t", "");
    }

    // —— Teacher：v6 medium（可选），直接走 SimdPaddle，避免依赖 OcrRecognizer 的档位枚举 ——

    private sealed class Teacher
    {
        public required Func<FrameData, OcrResult> Run { get; init; }
        public required Action Dispose { get; init; }
        public Dictionary<string, string> Texts { get; } = new();
    }

    private Teacher? TryLoadTeacher()
    {
        string? dir = Environment.GetEnvironmentVariable("EFOOTBALL_OCR_TEACHER_DIR") ?? FindCandidatesDir();
        if (dir is null) return null;
        string det = Path.Combine(dir, "v6_medium_det.onnx");
        string rec = Path.Combine(dir, "v6_medium_rec.onnx");
        if (!File.Exists(det) || !File.Exists(rec)) return null;

        string cls = RepoModel("models", "v5", "ch_PP-LCNet_x0_25_textline_ori_cls_mobile.onnx");
        string keys = RepoModel("models", "v6", "ppocrv6_small_dict.txt");
        try
        {
            var ocr = Sdcb.SimdPaddleOCR.PaddleOcrAll.Load(det, cls, rec, keys,
                new Sdcb.SimdPaddleOCR.PaddleOcrOptions
                {
                    UseDirectionClassification = false,
                    Detector = new() { Backend = Sdcb.SimdPaddleOCR.OcrBackend.Cpu },
                    Classifier = new() { Backend = Sdcb.SimdPaddleOCR.OcrBackend.Cpu },
                    Recognizer = new() { Backend = Sdcb.SimdPaddleOCR.OcrBackend.Cpu },
                });
            return new Teacher
            {
                Run = f =>
                {
                    var result = ocr.Run(f.Bgra, f.Width, f.Height, f.Width * 4,
                        Sdcb.SimdPaddleOCR.ImagePixelFormat.Bgra32);
                    var words = new List<OcrWord>(result.Lines.Length);
                    foreach (var line in result.Lines)
                    {
                        if (string.IsNullOrWhiteSpace(line.Text)) continue;
                        var b = line.Box;
                        float minX = Math.Min(Math.Min(b.X1, b.X2), Math.Min(b.X3, b.X4));
                        float maxX = Math.Max(Math.Max(b.X1, b.X2), Math.Max(b.X3, b.X4));
                        float minY = Math.Min(Math.Min(b.Y1, b.Y2), Math.Min(b.Y3, b.Y4));
                        float maxY = Math.Max(Math.Max(b.Y1, b.Y2), Math.Max(b.Y3, b.Y4));
                        words.Add(new OcrWord(line.Text,
                            Math.Clamp(minX / f.Width, 0, 1),
                            Math.Clamp(minY / f.Height, 0, 1),
                            Math.Clamp((maxX - minX) / f.Width, 0, 1),
                            Math.Clamp((maxY - minY) / f.Height, 0, 1),
                            line.RecognitionScore));
                    }
                    return new OcrResult(words, f.Width, f.Height);
                },
                Dispose = ocr.Dispose,
            };
        }
        catch (Exception ex)
        {
            _out.WriteLine($"（Teacher 加载失败，退化为 Tiny vs Small：{ex.Message}）");
            return null;
        }
    }

    // —— 指标与报告 ——

    private sealed class Row(string name)
    {
        public string Name { get; } = name;
        public Dictionary<string, string> Texts { get; } = new();
        public Dictionary<string, double> Ms { get; } = new();
        public List<string> Misses { get; } = new();
        public List<string> Failures { get; } = new();
        public int Hits { get; set; }
        public double AvgMs => Ms.Count == 0 ? 0 : Ms.Values.Average();
        public double MaxMs => Ms.Count == 0 ? 0 : Ms.Values.Max();
    }

    private static double MeanCer(Row cand, IReadOnlyDictionary<string, string> reference)
    {
        var cers = new List<double>();
        foreach (var (file, rtext) in reference)
        {
            if (!cand.Texts.TryGetValue(file, out var ctext)) continue;
            cers.Add(Cer(ctext, rtext));
        }
        return cers.Count == 0 ? 0 : cers.Average();
    }

    private static string Worst(Row cand, IReadOnlyDictionary<string, string> reference)
    {
        return reference
            .Select(kv => (File: Path.GetFileName(kv.Key), Cer: Cer(cand.Texts.GetValueOrDefault(kv.Key, ""), kv.Value)))
            .OrderByDescending(x => x.Cer)
            .Take(3)
            .Select(x => $"{x.File} {x.Cer:P0}")
            .DefaultIfEmpty("—")
            .Aggregate((a, b) => a + "；" + b);
    }

    private static string BuildReport(List<Row> rows, Teacher? teacher)
    {
        var sb = new StringBuilder();
        sb.AppendLine("# OCR 档位真值对照 2026-12-04");
        sb.AppendLine($"参考：{(teacher is null ? "small（Teacher 缺失）" : "v6 medium")}");
        sb.AppendLine();
        foreach (var row in rows)
        {
            sb.AppendLine($"## {row.Name}");
            sb.AppendLine($"命中 {row.Hits}/{KeywordFrames.Length}；平均 {row.AvgMs:F0} ms；最慢 {row.MaxMs:F0} ms");
            if (row.Failures.Count > 0)
                sb.AppendLine("失败帧：" + string.Join("；", row.Failures));
            foreach (var (file, ms) in row.Ms.OrderByDescending(kv => kv.Value))
                sb.AppendLine($"{Path.GetFileName(file)}\t{ms:F0} ms\t{row.Texts[file]}");
            sb.AppendLine();
        }
        return sb.ToString();
    }

    /// <summary>Levenshtein / 参考长度；参考为空返回 0。</summary>
    private static double Cer(string actual, string reference)
    {
        if (reference.Length == 0) return 0;
        int n = actual.Length, m = reference.Length;
        var prev = new int[m + 1];
        var cur = new int[m + 1];
        for (int j = 0; j <= m; j++) prev[j] = j;
        for (int i = 1; i <= n; i++)
        {
            cur[0] = i;
            for (int j = 1; j <= m; j++)
            {
                int cost = actual[i - 1] == reference[j - 1] ? 0 : 1;
                cur[j] = Math.Min(Math.Min(cur[j - 1] + 1, prev[j] + 1), prev[j - 1] + cost);
            }
            (prev, cur) = (cur, prev);
        }
        return (double)prev[m] / m;
    }

    private static string? FindCandidatesDir()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        for (int i = 0; i < 8 && dir is not null; i++, dir = dir.Parent)
        {
            var p = Path.Combine(dir.FullName, "tools", "ocr_candidates_20261028");
            if (Directory.Exists(p)) return p;
        }
        return null;
    }

    private static string RepoModel(params string[] parts)
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        for (int i = 0; i < 8 && dir is not null; i++, dir = dir.Parent)
        {
            var p = Path.Combine(new[] { dir.FullName, "src", "EfootballBot" }.Concat(parts).ToArray());
            if (File.Exists(p)) return p;
        }
        throw new FileNotFoundException("仓库模型缺失: " + string.Join('/', parts));
    }
}
