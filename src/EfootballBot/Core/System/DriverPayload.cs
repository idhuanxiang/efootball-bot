using System.IO;
using System.Net.Http;
using System.Reflection;
using System.Security.Cryptography;

namespace EfootballBot.Core.System;

/// <summary>ViGEmBus 安装器：常量、释放/下载与哈希校验。
/// 默认随 exe 内嵌；CI 用 -p:ExternalDriver=true 发布时改为从 R2 下载（SHA256 仍由调用方校验）。</summary>
internal static class DriverPayload
{
    public const string ResourceName = "EfootballBot.ViGEmBusSetup.exe";

    /// <summary>ViGEmBus_1.22.0_x64_x86_arm64.exe 官方文件 SHA256（大写十六进制）。</summary>
    public const string ExpectedSha256 = "89220A7865076B342892F98865F3499FB7C4CFD673159E89D352C360FD014C6A";

    /// <summary>把安装器释放到目标路径（覆盖已有文件）：优先用内嵌资源，外置发布时从 R2 下载。</summary>
    public static async Task ReleaseToAsync(string targetPath, CancellationToken ct)
    {
        string? dir = Path.GetDirectoryName(targetPath);
        if (!string.IsNullOrEmpty(dir))
        {
            Directory.CreateDirectory(dir);
        }

        using Stream? embedded = typeof(DriverPayload).Assembly.GetManifestResourceStream(ResourceName);
        if (embedded is not null)
        {
            await using FileStream fs = File.Create(targetPath);
            await embedded.CopyToAsync(fs, ct);
            return;
        }

        // 外置发布（-p:ExternalDriver=true）：内置资源不存在，按需下载官方安装器。
        string? baseUrl = Updater.R2PublicBaseUrl;
        if (string.IsNullOrWhiteSpace(baseUrl))
        {
            throw new InvalidOperationException("内置驱动资源缺失，且当前版本未配置驱动下载地址。");
        }

        string url = baseUrl.TrimEnd('/') + "/drivers/ViGEmBusSetup.exe";
        using var http = new HttpClient { Timeout = TimeSpan.FromMinutes(5) };
        using var resp = await http.GetAsync(url, HttpCompletionOption.ResponseHeadersRead, ct);
        if (!resp.IsSuccessStatusCode)
        {
            throw new InvalidOperationException($"驱动安装器下载失败（HTTP {(int)resp.StatusCode}）：{url}");
        }

        await using (FileStream fs = File.Create(targetPath))
        {
            await resp.Content.CopyToAsync(fs, ct);
        }
    }

    /// <summary>计算文件的 SHA256，返回大写十六进制字符串。</summary>
    public static string ComputeSha256(string path)
    {
        using SHA256 sha = SHA256.Create();
        using FileStream fs = File.OpenRead(path);
        return Convert.ToHexString(sha.ComputeHash(fs));
    }
}
