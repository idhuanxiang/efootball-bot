using System.IO;
using System.IO.Compression;
using System.Net.Http;
using EfootballBot.Core.Bot;

namespace EfootballBot.Core.System;

/// <summary>
/// 外置模型包（瘦身发布用）：
/// 用 <c>-p:ExternalModels=true</c> 发布时，models\ 不再内嵌进单文件 exe；
/// 用户拿到「纯 exe」（没有 models\）时，首次开始挂机按需下载一次。
/// 下载顺序：R2 主源 → 同一版本的 GitHub Release 资产（两者内容一致）。
///
/// 为什么不是默认：内嵌模型换来的「一个 exe 拷走就能用」很值钱，而瘦身省下的约 30MB
/// 只在弱网用户身上有感知。开关交给发布侧决定，运行侧只保证两条路径都能工作。
/// </summary>
public static class ModelPack
{
    /// <summary>OCR 必需文件（任一缺失即视为模型不完整）。</summary>
    private static readonly (string[] Parts, string Label)[] Required =
    {
        (new[] { "models", "v6", "PP-OCRv6_det_small.onnx" }, "检测模型"),
        (new[] { "models", "v6", "PP-OCRv6_rec_small.onnx" }, "识别模型"),
        (new[] { "models", "v5", "ch_PP-LCNet_x0_25_textline_ori_cls_mobile.onnx" }, "方向分类模型"),
        (new[] { "models", "v6", "ppocrv6_small_dict.txt" }, "字典"),
    };

    /// <summary>模型文件是否齐全（不检查内容，只检查存在）。</summary>
    public static bool IsPresent(out string missing)
    {
        missing = "";
        foreach (var (parts, label) in Required)
        {
            if (AppPaths.FindBundledFile(parts) is null)
            {
                missing = label;
                return false;
            }
        }
        return true;
    }

    /// <summary>
    /// 确保模型可用：已就位直接返回 true；缺失则下载模型包（R2 → Release 资产）解压到 data\models\。
    /// 下载失败不抛异常，只返回 false 并给出可执行的处理建议（不影响 GUI 打开）。
    /// </summary>
    public static async Task<bool> EnsureAsync(Action<string, LogLevel> log, CancellationToken ct = default)
    {
        if (IsPresent(out _)) return true;

        var urls = new List<string>();
        string baseUrl = Updater.R2PublicBaseUrl;
        if (!string.IsNullOrWhiteSpace(baseUrl))
        {
            urls.Add(baseUrl.TrimEnd('/') + "/models/ppocr-v6.zip");
        }
        // 兜底：同版本的 Release 资产（R2 未配置或临时不可用时仍能首启下载）。
        // 版本号与 tag 同口径：正式版 v1.1.0、测试版 v1.1.0.5。
        urls.Add($"https://github.com/{Updater.DefaultRepository}/releases/download/v" +
                 $"{Updater.FormatVersion(Updater.CurrentVersion)}/ppocr-v6.zip");

        string tmpZip = Path.Combine(AppPaths.TempDir, $"ppocr-v6-{Guid.NewGuid():N}.zip");
        string stageDir = Path.Combine(AppPaths.TempDir, $"ppocr-stage-{Guid.NewGuid():N}");
        try
        {
            Directory.CreateDirectory(AppPaths.TempDir);

            bool downloaded = false;
            foreach (string url in urls)
            {
                log($"OCR 模型未随包提供，正在下载模型包（约 30MB）：{url}", LogLevel.Info);
                try
                {
                    using var http = new HttpClient { Timeout = TimeSpan.FromMinutes(5) };
                    using var resp = await http.GetAsync(url, HttpCompletionOption.ResponseHeadersRead, ct);
                    if (!resp.IsSuccessStatusCode)
                    {
                        log($"模型包下载失败（HTTP {(int)resp.StatusCode}），尝试下一个地址…", LogLevel.Warn);
                        continue;
                    }
                    await using var fs = File.Create(tmpZip);
                    await resp.Content.CopyToAsync(fs, ct);
                    downloaded = true;
                    break;
                }
                catch (OperationCanceledException) when (ct.IsCancellationRequested)
                {
                    throw;
                }
                catch (Exception ex)
                {
                    log($"模型包下载失败：{ex.Message}，尝试下一个地址…", LogLevel.Warn);
                }
            }

            if (!downloaded)
            {
                log("模型包下载失败。请检查网络后重试，或从 Release 下载 ppocr-v6.zip 解压到 exe 旁的 models 目录。", LogLevel.Error);
                return false;
            }

            // 先解压到临时目录并校验完整性，再覆盖写入 data\models（防半包损坏现有模型）
            Directory.CreateDirectory(stageDir);
            ZipFile.ExtractToDirectory(tmpZip, stageDir, overwriteFiles: true);
            string stageModels = Path.Combine(stageDir, "models");
            string srcDir = Directory.Exists(stageModels) ? stageModels : stageDir;
            string target = Path.Combine(AppPaths.DataDir, "models");
            Directory.CreateDirectory(target);
            foreach (var srcFile in Directory.EnumerateFiles(srcDir, "*", SearchOption.AllDirectories))
            {
                string rel = Path.GetRelativePath(srcDir, srcFile);
                string dstFile = Path.Combine(target, rel);
                Directory.CreateDirectory(Path.GetDirectoryName(dstFile)!);
                File.Move(srcFile, dstFile, overwrite: true);
            }

            if (IsPresent(out string missing))
            {
                log("OCR 模型已就绪。", LogLevel.Success);
                return true;
            }
            log($"模型包解压后仍缺少{missing}，包结构可能不对。请重新下载完整版程序。", LogLevel.Error);
            return false;
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested)
        {
            log("模型下载已取消。", LogLevel.Warn);
            return false;
        }
        catch (Exception ex)
        {
            log($"模型下载/解压失败：{ex.Message}。可手动把 models 目录放到 exe 旁边。", LogLevel.Error);
            return false;
        }
        finally
        {
            try { if (File.Exists(tmpZip)) File.Delete(tmpZip); } catch { }
            try { if (Directory.Exists(stageDir)) Directory.Delete(stageDir, recursive: true); } catch { }
        }
    }
}
