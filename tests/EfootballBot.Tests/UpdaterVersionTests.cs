using EfootballBot.Core.System;
using Xunit;

namespace EfootballBot.Tests;

// 版本号截断回归（2026-10-15 "本地还是老版本" 反馈）：Updater 旧写法 ToString(3) 把测试版
// 2.0.5.3 截成 2.0.5 —— 与远端比较永远更小，更新提示永不消失、更新完还提示；
// 关于页/更新横幅/启动日志/反馈包显示的版本号也全部停在旧段位
public class UpdaterVersionTests
{
    [Theory]
    [InlineData("2.0.5.3", "2.0.5.3")] // 测试版：4 段全保留
    [InlineData("2.0.5.1", "2.0.5.1")]
    [InlineData("2.0.6.0", "2.0.6")]   // 正式版（程序集 revision 恒补 0）：渲染 3 段
    [InlineData("2.0.4", "2.0.4")]     // 3 段 Version（revision=-1，负字段省略）
    public void FormatVersion_TestVersionKeepsAllSegments(string input, string expected)
        => Assert.Equal(expected, Updater.FormatVersion(Version.Parse(input)));

    [Fact]
    public void FormatVersion_Null_ReturnsPlaceholder()
        => Assert.Equal("0.0.0", Updater.FormatVersion(null));

    [Fact]
    public void CurrentVersion_KeepsFourthSegment()
    {
        // 程序集版本来自 csproj <Version>：测试版第 4 段必须在（截断则本断言失败）。
        // 版本线 2026-11-29 从 9.x 重置为 1.0.0 起算，这里的"合理基线"下限随之降到 1；
        // 它挡的是读到 0.0.0（csproj 未被取到）这种失败形态，不是锁某个具体版本。
        var v = Updater.CurrentVersion;
        Assert.True(v.Major >= 1);
        Assert.NotEqual(-1, v.Revision);
    }


    // ---- GitHub Raw 清单方案（2026-11-26）：验证 CI 写入的清单格式与 Updater 读取契约一致 ----
    [Fact]
    public void RawManifest_版本化清单格式_能被解析()
    {
        // CI 写入仓库 update/latest.json 的实际格式
        const string json = "{\"version\":\"9.0.3\",\"file\":\"EfootballBot.exe\"," +
            "\"sha256\":\"2319aac85e0cc7fbbbb54ead5c6fb04c3080546157683ae5f87c06a944250c81\",\"size\":131449357}";
        var opts = new System.Text.Json.JsonSerializerOptions { PropertyNameCaseInsensitive = true };
        var m = System.Text.Json.JsonSerializer.Deserialize<RawManifestProbe>(json, opts);
        Assert.NotNull(m);
        Assert.Equal("9.0.3", m!.Version);
        Assert.Equal("EfootballBot.exe", m.File);
        Assert.Equal(131449357, m.Size);
        Assert.StartsWith("2319aac8", m.Sha256 ?? "");
    }

    // 与 Updater.R2Manifest 同形状的探针（私有类型不可直接测，验证反序列化契约）
    private sealed record RawManifestProbe(string Version, long Size, string? Sha256, string? File);

    [Fact]
    public void RawManifestBaseUrl_指向本仓库main分支()
        => Assert.Equal("https://raw.githubusercontent.com/idhuanxiang/efootball-bot/main/update",
            Updater.RawManifestBaseUrl);

    [Fact]
    public void SelectFallbackManifest_TrustedCdnSingleCandidate_IsAccepted()
    {
        const string sha = "161bd4183c22deb32149de8b6c1baecce7dcdc6e277b0f05d942637e927e4fb2";
        var picked = Updater.SelectFallbackManifest(new[]
        {
            new Updater.FallbackManifestCandidate("cdn.jsdelivr.net", true, new Version(1, 1, 2), 129004049, sha, "EfootballBot-1.1.2.exe"),
        });
        Assert.NotNull(picked);
        Assert.Equal("cdn.jsdelivr.net", picked!.Source);
    }

    [Fact]
    public void SelectFallbackManifest_SingleUntrustedMirror_IsRejected()
    {
        const string sha = "161bd4183c22deb32149de8b6c1baecce7dcdc6e277b0f05d942637e927e4fb2";
        var picked = Updater.SelectFallbackManifest(new[]
        {
            new Updater.FallbackManifestCandidate("ghfast.top", false, new Version(1, 1, 2), 129004049, sha, "EfootballBot-1.1.2.exe"),
        });
        Assert.Null(picked);
    }

    [Fact]
    public void SelectFallbackManifest_TwoIndependentMirrorsSameHash_AreAccepted()
    {
        const string sha = "161bd4183c22deb32149de8b6c1baecce7dcdc6e277b0f05d942637e927e4fb2";
        var picked = Updater.SelectFallbackManifest(new[]
        {
            new Updater.FallbackManifestCandidate("ghfast.top", false, new Version(1, 1, 2), 129004049, sha, "EfootballBot-1.1.2.exe"),
            new Updater.FallbackManifestCandidate("ghproxy.net", false, new Version(1, 1, 2), 129004049, sha.ToUpperInvariant(), "EfootballBot-1.1.2.exe"),
        });
        Assert.NotNull(picked);
        Assert.Equal(new Version(1, 1, 2), picked!.Version);
    }

    [Fact]
    public void SelectFallbackManifest_TwoMirrorsNewerVersion_OverridesStaleCdn()
    {
        const string shaOld = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        const string shaNew = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        var picked = Updater.SelectFallbackManifest(new[]
        {
            new Updater.FallbackManifestCandidate("cdn.jsdelivr.net", true, new Version(1, 1, 1), 128000000, shaOld, "EfootballBot-1.1.1.exe"),
            new Updater.FallbackManifestCandidate("ghfast.top", false, new Version(1, 1, 2), 129004049, shaNew, "EfootballBot-1.1.2.exe"),
            new Updater.FallbackManifestCandidate("gh-proxy.com", false, new Version(1, 1, 2), 129004049, shaNew, "EfootballBot-1.1.2.exe"),
        });
        Assert.NotNull(picked);
        Assert.Equal(new Version(1, 1, 2), picked!.Version);
    }

    private static Updater.GhRelease Release(string tag, int day, bool preview = false, bool draft = false,
        string? digest = null, string? notes = null, string asset = "EfootballBot.exe") =>
        new(tag, null, preview, draft, new DateTime(2026, 12, day), notes, [new(asset, 42, digest)]);

    [Fact]
    public void GitHubFallback_RejectsV2AlphaAndDrafts_AndOrdersByCVersion()
    {
        var result = Updater.EvaluateGitHubReleases([
            Release("v2.0.0-alpha.12", 7, preview: true),
            Release("v2.0.0", 7, asset: "EfootballBot-2.0.0.exe"),
            Release("v99.0.0", 7, draft: true),
            Release("v1.4.0", 6),
            Release("v1.3.9", 7),
            Release("r1.8.0", 7),
            Release("v1.9", 7),
        ], Updater.DefaultRepository, includePrerelease: true, new Version(1, 3, 4, 0));

        Assert.True(result.IsAvailable);
        Assert.Equal(new Version(1, 4, 0), result.Info!.Version);
    }

    [Fact]
    public void GitHubFallback_StableSkipsFlagsAndFourPartTags_WhilePreviewIncludesBoth()
    {
        var releases = new[]
        {
            Release("v1.4.0", 2),
            Release("v1.5.0", 5, preview: true),
            Release("v1.4.1.10", 3), // CI treats 4 segments as a C preview even if its flag was omitted.
            Release("v1.4.1.2", 4),
        };
        var current = new Version(1, 3, 4, 0);
        Assert.Equal(new Version(1, 4, 0),
            Updater.EvaluateGitHubReleases(releases, Updater.DefaultRepository, false, current).Info!.Version);
        Assert.Equal(new Version(1, 5, 0),
            Updater.EvaluateGitHubReleases(releases, Updater.DefaultRepository, true, current).Info!.Version);
        Assert.Equal(new Version(1, 4, 1, 10),
            Updater.EvaluateGitHubReleases(releases.Where(r => !r.Prerelease), Updater.DefaultRepository, true, current).Info!.Version);
    }

    [Fact]
    public void GitHubFallback_AlreadyLatestIgnoresNewerV2Release()
    {
        var result = Updater.EvaluateGitHubReleases([
            Release("v2.0.0-alpha.12", 7, preview: true),
            Release("v1.3.4", 6),
        ], Updater.DefaultRepository, true, new Version(1, 3, 4, 0));

        Assert.True(result.UpToDate);
        Assert.False(result.IsError);
    }

    [Fact]
    public void GitHubFallback_UsesCanonicalAssetDigestAndExactReleaseTag()
    {
        string apiHash = new('A', 64);
        string noteHash = new('b', 64);
        var result = Updater.EvaluateGitHubReleases([
            Release("V1.4.0", 7, digest: $"sha256:{apiHash}", notes: $"SHA256 EfootballBot.exe: {noteHash}"),
        ], "example/fork", true, new Version(1, 3, 4, 0));

        Assert.Equal(apiHash.ToLowerInvariant(), result.Info!.ExpectedSha256);
        Assert.EndsWith("/example/fork/releases/download/V1.4.0/EfootballBot.exe", result.Info.DownloadUrls.Last());
    }

    [Fact]
    public void GitHubFallback_OldZipUsesNotesOrLeavesChecksumUnset()
    {
        const string zip = "efootball-bot-win-x64.zip";
        string hash = new('c', 64);
        var current = new Version(1, 3, 4, 0);
        var result = Updater.EvaluateGitHubReleases([
            Release("v1.4.0", 7, asset: zip, notes: $"SHA256 {zip}: {hash}", digest: "sha256:invalid"),
        ], Updater.DefaultRepository, false, current);
        Assert.False(result.Info!.SingleExecutable);
        Assert.Equal(hash, result.Info.ExpectedSha256);
        var missing = Updater.EvaluateGitHubReleases([
            Release("v1.4.0", 7, asset: zip, notes: $"SHA256 {zip}: {hash}f"),
        ], Updater.DefaultRepository, false, current);
        Assert.True(missing.IsAvailable); // Still discoverable; UpdateApplier refuses automatic installation.
        Assert.Null(missing.Info!.ExpectedSha256);
    }

}
