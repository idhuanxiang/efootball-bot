using System.Net.Http;
using System.Net.Http.Json;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace EfootballBot.Core.System;

/// <summary>
/// 自动更新。版本检查：主源清单（对象存储/CDN 直连，10 秒超时）→ GitHub Releases API（兜底，
/// api.github.com 与 github.com 下载域不同路，实测裸网可达）。下载不区分来源，统一走
/// 候选链：主源直连 → 加速镜像前缀 → GitHub 直连（UpdateApplier 逐个尝试，60 秒无数据
/// 即换下一个），下载完成后按 SHA256 校验（主源清单或 Release 正文提供）——镜像被篡改或
/// 发错版本都会因哈希不匹配被弃用并切换下一通道。
/// <para>主源基址的优先级：环境变量 <see cref="PrimaryBaseUrlEnvVar"/> → config.json 的
/// Update.PrimaryBaseUrl → 编译期常量 <see cref="BuiltInPrimaryBaseUrl"/>。空 = 未启用，
/// 候选链自动跳过该通道（发布时只需在 CI 里配好桶，客户端不用改代码）。</para>
/// </summary>
public static class Updater
{
    /// <summary>GitHub 仓库地址（owner/repo），无需用户手动填写。</summary>
    public const string DefaultRepository = "idhuanxiang/efootball-bot";

    /// <summary>
    /// 编译期内置的主源基址（自建 Cloudflare R2 公开桶，2026-11-26）：
    /// 版本检查首选 Raw 清单 → 本桶（Mica/Glass 主源，国内直连、无 API 限流）→ GitHub API 兜底；
    /// 下载候选链含本桶直连 → 加速镜像 → GitHub 直连。
    /// 桶由本 fork 自己控制、CI 发版时自动上传 exe/zip/补丁/清单，不受原作者影响。
    /// </summary>
    public const string BuiltInPrimaryBaseUrl = "https://pub-e6a361994f044baaaf4850ed7c9f2449.r2.dev";

    /// <summary>
    /// GitHub Raw 清单基址（2026-11-26 改用）：raw.githubusercontent.com 不走 api.github.com
    /// 的 60 次/小时匿名限流，实测国内直连可通、ghfast.top 镜像可兜底。
    /// CI 发版时把版本清单写入仓库 update/latest.json（与 exe 同仓、无需 Cloudflare 账号）。
    /// </summary>
    public const string RawManifestBaseUrl =
        "https://raw.githubusercontent.com/idhuanxiang/efootball-bot/main/update";

    /// <summary>环境变量：临时把主源指向新桶/另一台机器做验证，不必改 config.json。</summary>
    public const string PrimaryBaseUrlEnvVar = "EFOOTBALL_UPDATE_BASE";

    /// <summary>当前生效的主更新源基址（对象存储 / CDN 直链根，协议 + 域名 + 路径，末尾不带 /）。
    /// 空 = 未启用，候选链退回「加速镜像 → GitHub 直连」。启动时由 <see cref="Configure"/> 按
    /// 环境变量 → config.json → 内置常量 的顺序赋值。</summary>
    public static string PrimaryBaseUrl { get; private set; } = BuiltInPrimaryBaseUrl;

    /// <summary>旧名保留（模型包下载与既有调用方在用），等价于 <see cref="PrimaryBaseUrl"/>。
    /// internal set 供测试切换来源；赋值统一走 <see cref="NormalizeBaseUrl"/>，脏值落成空串。</summary>
    public static string R2PublicBaseUrl
    {
        get => PrimaryBaseUrl;
        internal set => PrimaryBaseUrl = NormalizeBaseUrl(value);
    }

    private static readonly object CacheLock = new();

    /// <summary>应用配置里的主源基址（启动时调一次；不调则用内置常量）。
    /// 优先级：环境变量 &gt; 传入值（config.json）&gt; 内置常量。切源后版本检查缓存作废。</summary>
    public static void Configure(string? configuredBaseUrl)
    {
        string? env = Environment.GetEnvironmentVariable(PrimaryBaseUrlEnvVar);
        string picked = !string.IsNullOrWhiteSpace(env) ? env!
            : !string.IsNullOrWhiteSpace(configuredBaseUrl) ? configuredBaseUrl!
            : BuiltInPrimaryBaseUrl;
        PrimaryBaseUrl = NormalizeBaseUrl(picked);
        lock (CacheLock)
        {
            _cachedResult = null;
            _cacheKey = null;
            _cacheTime = DateTime.MinValue;
        }
    }

    /// <summary>基址归一化：去首尾空白、去末尾斜杠、只认 http/https 绝对地址。
    /// 手输/复制带的空格、结尾 /、或误填成 ftp:// 与裸域名都落成空串（= 不启用该通道），
    /// 而不是拼出 "https://host//latest.json" 这种照样 404 的地址。</summary>
    internal static string NormalizeBaseUrl(string? raw)
    {
        if (string.IsNullOrWhiteSpace(raw)) return "";
        string trimmed = raw.Trim().TrimEnd('/');
        if (!Uri.TryCreate(trimmed, UriKind.Absolute, out var uri)) return "";
        if (uri.Scheme != Uri.UriSchemeHttp && uri.Scheme != Uri.UriSchemeHttps) return "";
        if (string.IsNullOrEmpty(uri.Host)) return "";
        return trimmed;
    }

    /// <summary>清单里的 file 字段只允许「纯文件名」：带路径分隔符/查询串/上跳的脏值一律
    /// 回退到默认名，避免被远端清单把下载地址指到桶外或拼出越权路径。</summary>
    /// <summary>解析版本号：支持 semver 预发布后缀（如 9.0.7-beta1），System.Version.TryParse 不支持（审查修复④）。</summary>
    internal static bool TryParseVersion(string text, out Version version)
    {
        string v = text?.Trim().TrimStart('v', 'V') ?? "";
        int dash = v.IndexOf('-');
        if (dash > 0) v = v[..dash];
        return Version.TryParse(v, out version!);
    }

    /// <summary>
    /// 版本号比较：先补齐到 4 段再比（Version 未指定段=-1，会让 9.0.7 &lt; 9.0.7.0，
    /// 把"清单三段号 vs 程序集四段号"误判成清单落后，白跳过主源/Raw——复查修复）。
    /// </summary>
    internal static int CompareVersion(Version a, Version b)
    {
        static Version Pad(Version v) => new(
            Math.Max(v.Major, 0), Math.Max(v.Minor, 0),
            Math.Max(v.Build, 0), Math.Max(v.Revision, 0));
        return Pad(a).CompareTo(Pad(b));
    }

    internal static string ResolveManifestFileName(string? file)
    {
        const string fallback = "EfootballBot.exe";
        if (string.IsNullOrWhiteSpace(file)) return fallback;
        string name = file.Trim();
        if (name.Length > 128) return fallback;
        if (name.Contains('/') || name.Contains('\\') || name.Contains('?') || name.Contains('#') ||
            name.Contains(':') || name.Contains("..")) return fallback;
        if (!name.EndsWith(".exe", StringComparison.OrdinalIgnoreCase)) return fallback;
        return name;
    }

    /// <summary>设置页展示用的一句话通道描述（真实生效值，不是配置意向）。</summary>
    public static string DescribeChannel()
    {
        // 2026-11-26：版本检查已改走 Raw 清单（无 API 限流），这句描述的是"下载"通道，
        // 不再用"未配置主源"制造误解——Raw 清单不是下载源，131MB 的 exe 仍走镜像/GitHub。
        if (string.IsNullOrEmpty(PrimaryBaseUrl))
            return "查版本：主源R2→Raw→GitHub；下载：主源→加速镜像→GitHub";
        string host = Uri.TryCreate(PrimaryBaseUrl, UriKind.Absolute, out var uri) ? uri.Host : PrimaryBaseUrl;
        return $"查版本：{host}→Raw→GitHub；下载：主源→加速镜像→GitHub";
    }

    /// <summary>下载加速镜像前缀（第三方 GitHub 反代，拼在完整原始 URL 前）。镜像清单与「GitHub 访问加速」
    /// 页共用 <see cref="FastGithubKernel.MirrorPrefixes"/>：2026-11-09 实测 ghfast.top / ghproxy.net /
    /// gh-proxy.com 可用（速度随时段波动），用户在下载加速卡里选的默认镜像排在最前。全部失败回退直连。</summary>
    public static IReadOnlyList<string> DownloadMirrorPrefixes => FastGithubKernel.MirrorPrefixes;

    /// <summary>GitHub Release API 的简化模型。</summary>
    internal sealed record GhRelease(
        string Tag_Name,
        string? Name,
        bool Prerelease,
        bool Draft,
        DateTime Published_at,
        string? Body,
        List<GhAsset> Assets
    );

    internal sealed record GhAsset(string Name, long Size, string? Digest);

    /// <summary>主源版本清单（CI 发版时写入桶内 latest.json / latest-pre.json）。
    /// File = 桶内二进制文件名（带版本号，正式版与测试版互不覆盖；老清单无此字段时
    /// 回退到固定的 EfootballBot.exe）。</summary>
    private sealed record R2Manifest(string Version, long Size, string? Sha256, string? File);

    private static readonly JsonSerializerOptions JsonOpts = new() { PropertyNameCaseInsensitive = true };

    /// <summary>本地版本号（来自 csproj Version 属性，保留全部字段——测试版 4 段如 2.0.5.4）。
    /// 旧写法 ToString(3) 把测试版截成 2.0.5：与远端 2.0.5.3 比较永远更小 → 更新提示永不消失、
    /// 更新完还提示更新；关于页/横幅/日志显示的版本号也停在旧的 v2.0.5
    /// （用户 2026-10-15 "本地还是老版本" 实测）。</summary>
    public static Version CurrentVersion { get; } =
        typeof(Updater).Assembly.GetName().Version ?? new Version(0, 0, 0);

    /// <summary>版本号展示：正式版（程序集 revision 恒补 0）或未定义 revision（-1）渲染三段
    /// v2.0.6；测试版第 4 段非 0，渲染四段 v2.0.5.4。直接 ToString() 会把正式版显示成 2.0.6.0，
    /// 而 ToString(4) 对 3 段版本不会省略 -1 字段。</summary>
    public static string FormatVersion(Version? v)
    {
        if (v is null) return "0.0.0";
        return v.Revision == 0 || v.Revision == -1 ? v.ToString(3) : v.ToString(4);
    }

    // ---- 缓存：避免频繁调用 API 触发限流（两源统一缓存，用户感知的是同一个"最新版本"） ----
    private static readonly TimeSpan CacheTtl = TimeSpan.FromMinutes(30);
    private static UpdateResult? _cachedResult;
    private static DateTime _cacheTime = DateTime.MinValue;
    private static string? _cacheKey; // 区分不同 includePrerelease

    /// <summary>可选 GitHub Token（从环境变量 GITHUB_TOKEN 读取），用于提高 API 限流上限。</summary>
    private static string? GithubToken => Environment.GetEnvironmentVariable("GITHUB_TOKEN");

    private static readonly string[] TrustedRawCdnTemplates =
    {
        "https://fastly.jsdelivr.net/gh/idhuanxiang/efootball-bot@main/update/{0}",
        "https://gcore.jsdelivr.net/gh/idhuanxiang/efootball-bot@main/update/{0}",
        "https://cdn.jsdelivr.net/gh/idhuanxiang/efootball-bot@main/update/{0}",
    };

    internal sealed record FallbackManifestCandidate(
        string Source,
        bool IsTrustedCdn,
        Version Version,
        long Size,
        string? Sha256,
        string? File);

    private static bool IsValidSha256Hex(string? sha)
    {
        if (string.IsNullOrWhiteSpace(sha) || sha.Trim().Length != 64) return false;
        foreach (char c in sha.Trim())
        {
            if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F')))
                return false;
        }
        return true;
    }

    internal static FallbackManifestCandidate? SelectFallbackManifest(
        IReadOnlyList<FallbackManifestCandidate> candidates)
    {
        if (candidates.Count == 0) return null;

        FallbackManifestCandidate? best = null;
        var groups = candidates
            .Where(c => IsValidSha256Hex(c.Sha256))
            .GroupBy(c => (
                Major: Math.Max(c.Version.Major, 0),
                Minor: Math.Max(c.Version.Minor, 0),
                Build: Math.Max(c.Version.Build, 0),
                Revision: Math.Max(c.Version.Revision, 0),
                Sha: c.Sha256!.Trim().ToLowerInvariant()));

        foreach (var g in groups)
        {
            bool trusted = g.Any(c => c.IsTrustedCdn)
                || g.Select(c => c.Source).Distinct(StringComparer.OrdinalIgnoreCase).Count() >= 2;
            if (!trusted) continue;

            var pick = g.FirstOrDefault(c => c.IsTrustedCdn) ?? g.First();
            if (best is null || CompareVersion(pick.Version, best.Version) > 0)
                best = pick;
        }

        return best;
    }

    /// <summary>检查最新版本：主源与 Raw 直连并发优先，均不可达时并发走 jsDelivr CDN 与多镜像共识，最后 GitHub API 兜底。</summary>
    /// <param name="force">true 时跳过缓存（手动检查时用）。</param>
    public static async Task<UpdateResult> CheckAsync(string? repository = null, bool includePrerelease = false, bool force = false)
    {
        repository ??= DefaultRepository;
        string key = $"{includePrerelease}";
        if (!force)
        {
            lock (CacheLock)
            {
                if (_cachedResult is not null && _cacheKey == key && DateTime.Now - _cacheTime < CacheTtl)
                    return _cachedResult;
            }
        }

        var errors = new List<string>();
        var primaryTask = CheckPrimaryAsync(includePrerelease, errors);
        var rawTask = CheckRawDirectAsync(includePrerelease, errors);
        var first = await Task.WhenAny(primaryTask, rawTask).ConfigureAwait(false);
        var other = ReferenceEquals(first, primaryTask) ? rawTask : primaryTask;
        var firstResult = await first.ConfigureAwait(false);
        if (firstResult is not null)
            await Task.WhenAny(other, Task.Delay(1500)).ConfigureAwait(false);
        else
            await other.ConfigureAwait(false);

        var primary = primaryTask.IsCompletedSuccessfully ? primaryTask.Result : null;
        var raw = rawTask.IsCompletedSuccessfully ? rawTask.Result : null;

        if (primary is { IsAvailable: true } && raw is { IsAvailable: true })
            return Cache(CompareVersion(raw.Info!.Version, primary.Info!.Version) >= 0 ? raw : primary, key);
        if (raw is { IsAvailable: true })
            return Cache(raw, key);
        if (primary is { IsAvailable: true })
            return Cache(primary, key);
        if (raw is { UpToDate: true })
            return Cache(raw, key);
        if (primary is { UpToDate: true })
            return Cache(primary, key);

        // 主源 R2 与 Raw 直连均不可达（常见于国内裸网）：并发探测可信 jsDelivr CDN 与多镜像共识清单
        var fallback = await CheckRawFallbackAsync(includePrerelease, errors).ConfigureAwait(false);
        if (fallback is not null)
            return Cache(fallback, key);

        var github = await CheckGitHubAsync(repository, includePrerelease).ConfigureAwait(false);
        if (!github.IsError)
            return Cache(github, key);

        if (!string.IsNullOrWhiteSpace(github.Message))
            errors.Add($"GitHub: {github.Message}");
        string summary = errors.Count > 0 ? string.Join("；", errors.Take(4)) : "全部通道超时或不可达";
        UpdateApplier.Log($"更新检查全部失败：{summary}");
        return UpdateResult.Error($"无法连接更新源（{summary}），请检查网络后重试");
    }

    private static async Task<R2Manifest?> FetchManifestAsync(string url, TimeSpan timeout)
    {
        using var http = new HttpClient { Timeout = timeout };
        http.DefaultRequestHeaders.UserAgent.ParseAdd("EfootballBot");
        return await http.GetFromJsonAsync<R2Manifest>(url, JsonOpts).ConfigureAwait(false);
    }

    /// <summary>GitHub Raw 直连清单检查（8 秒超时）。</summary>
    private static async Task<UpdateResult?> CheckRawDirectAsync(bool includePrerelease, List<string> errors)
    {
        string name = includePrerelease ? "latest-pre.json" : "latest.json";
        string url = $"{RawManifestBaseUrl}/{name}";
        try
        {
            var m = await FetchManifestAsync(url, TimeSpan.FromSeconds(8)).ConfigureAwait(false);
            if (m?.Version is null || !TryParseVersion(m.Version, out var remoteVer)) return null;
            if (CompareVersion(remoteVer, CurrentVersion) == 0)
                return UpdateResult.AlreadyLatest($"已是最新版本 v{FormatVersion(CurrentVersion)}");
            if (CompareVersion(remoteVer, CurrentVersion) < 0) return null;
            if (!IsValidSha256Hex(m.Sha256))
            {
                lock (errors) errors.Add("Raw清单缺少合法SHA256");
                UpdateApplier.Log("更新检查：Raw 直连清单缺少合法 SHA256，跳过该通道");
                return null;
            }
            return UpdateResult.Available(remoteVer, $"v{remoteVer}",
                BuildDownloadUrls(remoteVer, ResolveManifestFileName(m.File), githubFileName: "EfootballBot.exe"),
                m.Size, null, singleExecutable: true,
                expectedSha256: m.Sha256!.Trim().ToLowerInvariant());
        }
        catch (Exception ex)
        {
            string msg = $"Raw直连失败({ex.GetType().Name})";
            lock (errors) errors.Add(msg);
            UpdateApplier.Log($"更新检查：{msg} - {ex.Message}");
            return null;
        }
    }

    /// <summary>国内裸网兜底：并发探测 jsDelivr CDN 与多镜像前缀，通过可信 CDN 或 ≥2 镜像哈希共识防篡改。</summary>
    private static async Task<UpdateResult?> CheckRawFallbackAsync(bool includePrerelease, List<string> errors)
    {
        string name = includePrerelease ? "latest-pre.json" : "latest.json";
        string direct = $"{RawManifestBaseUrl}/{name}";

        var probes = new List<(string Url, string Source, bool IsTrustedCdn)>();
        foreach (string tpl in TrustedRawCdnTemplates)
        {
            string url = string.Format(tpl, name);
            string host = Uri.TryCreate(url, UriKind.Absolute, out var u) ? u.Host : url;
            probes.Add((url, host, true));
        }
        foreach (string prefix in FastGithubKernel.MirrorPrefixes)
        {
            string p = prefix.EndsWith('/') ? prefix : prefix + "/";
            string url = p + direct;
            string host = Uri.TryCreate(p, UriKind.Absolute, out var u) ? u.Host : p;
            probes.Add((url, host, false));
        }

        var tasks = probes.Select(async p =>
        {
            try
            {
                var m = await FetchManifestAsync(p.Url, TimeSpan.FromSeconds(8)).ConfigureAwait(false);
                if (m?.Version is null || !TryParseVersion(m.Version, out var ver)) return null;
                return new FallbackManifestCandidate(p.Source, p.IsTrustedCdn, ver, m.Size, m.Sha256, m.File);
            }
            catch
            {
                return null;
            }
        }).ToArray();

        var results = await Task.WhenAll(tasks).ConfigureAwait(false);
        var valid = results.Where(r => r is not null && CompareVersion(r.Version, CurrentVersion) >= 0)
            .Cast<FallbackManifestCandidate>()
            .ToList();

        var picked = SelectFallbackManifest(valid);
        if (picked is null)
        {
            lock (errors) errors.Add("CDN/镜像兜底未取得可信清单");
            UpdateApplier.Log("更新检查：CDN/镜像兜底均未取得可信清单，回退 GitHub API");
            return null;
        }

        UpdateApplier.Log($"更新检查命中兜底通道：{picked.Source} (v{FormatVersion(picked.Version)})");
        if (CompareVersion(picked.Version, CurrentVersion) == 0)
            return UpdateResult.AlreadyLatest($"已是最新版本 v{FormatVersion(CurrentVersion)}");

        return UpdateResult.Available(picked.Version, $"v{picked.Version}",
            BuildDownloadUrls(picked.Version, ResolveManifestFileName(picked.File), githubFileName: "EfootballBot.exe"),
            picked.Size, null, singleExecutable: true,
            expectedSha256: picked.Sha256!.Trim().ToLowerInvariant());
    }

    /// <summary>主源检查：读桶内版本清单（8 秒超时）。</summary>
    private static async Task<UpdateResult?> CheckPrimaryAsync(bool includePrerelease, List<string> errors)
    {
        if (string.IsNullOrEmpty(PrimaryBaseUrl)) return null;
        try
        {
            string manifestName = includePrerelease ? "latest-pre.json" : "latest.json";
            var m = await FetchManifestAsync($"{PrimaryBaseUrl}/{manifestName}", TimeSpan.FromSeconds(8)).ConfigureAwait(false);
            if (m?.Version is null || !TryParseVersion(m.Version, out var remoteVer)) return null;
            if (CompareVersion(remoteVer, CurrentVersion) == 0)
                return UpdateResult.AlreadyLatest($"已是最新版本 v{FormatVersion(CurrentVersion)}");
            if (CompareVersion(remoteVer, CurrentVersion) < 0) return null;
            if (!IsValidSha256Hex(m.Sha256))
            {
                lock (errors) errors.Add("主源R2清单缺少合法SHA256");
                UpdateApplier.Log("更新检查：主源 R2 清单缺少合法 SHA256，跳过该通道");
                return null;
            }

            return UpdateResult.Available(remoteVer, $"v{remoteVer}",
                BuildDownloadUrls(remoteVer, ResolveManifestFileName(m.File), githubFileName: "EfootballBot.exe"),
                m.Size, null, singleExecutable: true,
                expectedSha256: m.Sha256!.Trim().ToLowerInvariant());
        }
        catch (Exception ex)
        {
            string msg = $"主源R2失败({ex.GetType().Name})";
            lock (errors) errors.Add(msg);
            UpdateApplier.Log($"更新检查：{msg} - {ex.Message}");
            return null;
        }
    }

    /// <summary>兜底源检查：GitHub Releases API。</summary>
    private static async Task<UpdateResult> CheckGitHubAsync(string repository, bool includePrerelease)
    {
        if (string.IsNullOrWhiteSpace(repository) || !repository.Contains('/'))
            return UpdateResult.Error("未配置 GitHub 仓库地址（格式：owner/repo）");
        try
        {
            using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(12) };
            var url = $"https://api.github.com/repos/{repository}/releases?per_page=100";
            http.DefaultRequestHeaders.UserAgent.ParseAdd("EfootballBot");
            if (!string.IsNullOrWhiteSpace(GithubToken))
                http.DefaultRequestHeaders.Authorization =
                    new global::System.Net.Http.Headers.AuthenticationHeaderValue("token", GithubToken);

            using var resp = await http.GetAsync(url);
            if ((int)resp.StatusCode == 403 || (int)resp.StatusCode == 429)
                return UpdateResult.Error("GitHub API 限流，请稍后再试（匿名 60 次/小时）");
            resp.EnsureSuccessStatusCode();

            var releases = await resp.Content.ReadFromJsonAsync<List<GhRelease>>(JsonOpts);
            return EvaluateGitHubReleases(releases ?? [], repository, includePrerelease, CurrentVersion);
        }
        catch (HttpRequestException ex)
        {
            return UpdateResult.Error($"网络错误：{ex.Message}");
        }
        catch (Exception ex)
        {
            return UpdateResult.Error($"检查失败：{ex.Message}");
        }
    }

    /// <summary>在共用仓库里只选 C 版数字标签：三段正式版、四段测试版。</summary>
    internal static UpdateResult EvaluateGitHubReleases(IEnumerable<GhRelease> releases, string repository,
        bool includePrerelease, Version current)
    {
        GhRelease? latest = null;
        GhAsset? single = null;
        Version? remote = null;
        bool latestIsPreview = false;
        foreach (var release in releases)
        {
            if (release.Draft || release.Tag_Name is not string tag ||
                !Regex.IsMatch(tag, @"\A[vV]?[0-9]+(?:\.[0-9]+){2,3}\z") ||
                !Version.TryParse(tag.TrimStart('v', 'V'), out var version))
                continue;
            bool isPreview = release.Prerelease || version.Revision >= 0;
            if (!includePrerelease && isPreview)
                continue;

            // C 和 v2 共用仓库。即使以后 v2 也发三段正式版，其带版本号的
            // 便携包和 NSIS 安装器也不是 C 发布流程的固定资产名。
            var assets = release.Assets ?? [];
            var asset = assets.FirstOrDefault(a => a.Size > 0 &&
                            string.Equals(a.Name, "EfootballBot.exe", StringComparison.OrdinalIgnoreCase))
                ?? assets.FirstOrDefault(a => a.Size > 0 &&
                            string.Equals(a.Name, "efootball-bot-win-x64.zip", StringComparison.OrdinalIgnoreCase));
            if (asset is null)
                continue;

            int cmp = remote is null ? 1 : CompareVersion(version, remote);
            if (cmp < 0 || (cmp == 0 && latest is not null &&
                (isPreview == latestIsPreview
                    ? release.Published_at <= latest.Published_at
                    : isPreview)))
                continue;
            latest = release;
            single = asset;
            remote = version;
            latestIsPreview = isPreview;
        }

        if (latest is null || remote is null || single is null)
            return UpdateResult.Error("仓库没有可用的 C 版 Release");
        if (CompareVersion(remote, current) <= 0)
            return UpdateResult.AlreadyLatest($"已是最新版本 v{FormatVersion(current)}");

        // GitHub 资产自带的 sha256 与具体文件绑定；旧资产才回退到同名的发布说明。
        // 两处都缺时保留手动下载，UpdateApplier 仍拒绝无 SHA256 的自动安装。
        var apiHash = single.Digest?.StartsWith("sha256:", StringComparison.OrdinalIgnoreCase) == true
            ? single.Digest[7..] : null;
        var expectedSha256 = IsValidSha256Hex(apiHash)
            ? apiHash!.Trim().ToLowerInvariant()
            : ParseExpectedSha256(latest.Body, single.Name);
        bool isExe = single.Name.EndsWith(".exe", StringComparison.OrdinalIgnoreCase);
        string file = isExe ? $"EfootballBot-{remote}.exe" : single.Name;
        return UpdateResult.Available(remote, latest.Name ?? latest.Tag_Name,
            BuildDownloadUrls(remote, file, single.Name, repository, latest.Tag_Name),
            single.Size, latest.Body, isExe, expectedSha256);
    }

    /// <summary>构建下载候选地址序列（同一份字节的多个来源，任一成功即可，非分卷拼接）：
    /// 主源直连（已配置且目标是 exe 时）→ 各加速镜像 → GitHub 直连（恒在最后兜底）。
    /// CI 用同一构建产物发布到所有来源，ExpectedSha256 对全部候选一体适用。</summary>
    internal static List<string> BuildDownloadUrls(Version v, string fileName = "EfootballBot.exe",
        string? githubFileName = null, string repository = DefaultRepository, string? githubTag = null)
    {
        string tag = Uri.EscapeDataString(githubTag ?? $"v{v}");
        string asset = Uri.EscapeDataString(githubFileName ?? fileName);
        string gh = $"https://github.com/{repository}/releases/download/{tag}/{asset}";
        var urls = new List<string>();
        if (string.Equals(repository, DefaultRepository, StringComparison.OrdinalIgnoreCase) &&
            !string.IsNullOrEmpty(PrimaryBaseUrl) &&
            fileName.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
            urls.Add($"{PrimaryBaseUrl}/{fileName}");
        // 镜像链与内核下载同一条：默认镜像 → 其余预设 → 直连兜底（WithMirrors 内部去重）
        urls.AddRange(FastGithubKernel.WithMirrors(gh));
        return urls;
    }

    /// <summary>从 Release 正文解析 CI 追加的「SHA256 文件名: 64位十六进制」（取首个匹配）。
    /// 正文无此行（旧版 Release）返回 null；缺少期望哈希时安装器拒绝自动更新。</summary>
    internal static string? ParseExpectedSha256(string? body, string assetName)
    {
        if (string.IsNullOrWhiteSpace(body) || string.IsNullOrWhiteSpace(assetName)) return null;
        var m = Regex.Match(body,
            $@"SHA256\s+{Regex.Escape(assetName)}\s*:\s*([0-9a-fA-F]{{64}})(?![0-9a-fA-F])", RegexOptions.IgnoreCase);
        return m.Success ? m.Groups[1].Value.ToLowerInvariant() : null;
    }

    private static UpdateResult Cache(UpdateResult r, string key)
    {
        lock (CacheLock)
        {
            _cachedResult = r;
            _cacheKey = key;
            _cacheTime = DateTime.Now;
        }
        return r;
    }
}

/// <param name="DownloadUrls">下载候选地址序列（同一文件的多个来源，按优先级排列，
/// UpdateApplier 逐个尝试直到成功；不是分卷拼接）。</param>
/// <param name="SingleExecutable">true=裸 exe（下载后直接替换本体）；false=zip（解压整目录覆盖）。</param>
/// <param name="ExpectedSha256">期望的 SHA256（R2 清单、GitHub 资产摘要或 Release 正文提供）；
/// 缺失时安装器拒绝安装。</param>
public record UpdateInfo(Version Version, string Name, IReadOnlyList<string> DownloadUrls, long TotalBytes,
    string? Body, bool SingleExecutable, string? ExpectedSha256 = null);

public class UpdateResult
{
    public bool IsError { get; init; }
    public bool IsAvailable { get; init; }
    public bool UpToDate { get; init; }
    public bool Applied { get; init; }
    public string Message { get; init; } = "";
    public UpdateInfo? Info { get; init; }

    public static UpdateResult AlreadyLatest(string msg) => new() { UpToDate = true, Message = msg };
    public static UpdateResult Available(Version v, string name, IReadOnlyList<string> urls, long size, string? body,
        bool singleExecutable, string? expectedSha256 = null)
        => new() { IsAvailable = true, Info = new(v, name, urls, size, body, singleExecutable, expectedSha256), Message = $"发现新版本 v{v}" };
    public static UpdateResult Error(string msg) => new() { IsError = true, Message = msg };
    public static UpdateResult Success(string msg) => new() { Applied = true, Message = msg };
}
