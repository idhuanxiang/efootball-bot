using System;
using System.IO;
using System.Security.Cryptography;

namespace EfootballBot.Core.Vision.Sidecar;

/// <summary>
/// 侧车自安装：官方发布包把编译好的 vision-svc.exe 以资源形式内嵌在主 exe 里
/// （CI 用 <c>-p:SidecarExe=...</c> 传入），用户勾选开关时释放到
/// <c>data\vision\vision-svc.exe</c> 再启动——本机不需要装 Rust，也不依赖发布 zip 里
/// 额外带 vision\ 目录（自动更新的用户同样能拿到）。
/// 本地开发构建没有传该属性时视为未内嵌，保持原来的「请先 cargo build」提示。
/// </summary>
public static class SidecarInstaller
{
    private const string ResourceName = "EfootballBot.vision.vision-svc.exe";

    /// <summary>当前 exe 是否内嵌了侧车（本地不带 -p:SidecarExe 构建时为 false）。</summary>
    public static bool IsEmbedded =>
        typeof(SidecarInstaller).Assembly.GetManifestResourceInfo(ResourceName) is not null;

    /// <summary>最近一次释放失败的原因（供自检/设置页展示），成功时为 null。</summary>
    public static string? LastError { get; private set; }

    /// <summary>
    /// 解析要执行的侧车路径：配置指定且存在 → 用它；否则内嵌副本（必要时刷新）→ 目录候选。
    /// </summary>
    public static string? Resolve(string? configured)
    {
        if (!string.IsNullOrWhiteSpace(configured) && File.Exists(configured)) return configured;
        return EnsureInstalled() ?? VisionSidecarLocator.Locate(null);
    }

    /// <summary>
    /// 确保 <c>data\vision\vision-svc.exe</c> 与内嵌资源一致并返回路径；未内嵌或写入失败返回 null。
    /// 按 SHA256 比对（不是文件长度）：升级主程序后旧侧车会被替换，同长度的篡改/损坏也会被纠正。
    /// 侧车正在运行时文件被锁，本次沿用旧文件，下次启动再替换。
    /// </summary>
    public static string? EnsureInstalled()
    {
        LastError = null;
        try
        {
            using var res = typeof(SidecarInstaller).Assembly.GetManifestResourceStream(ResourceName);
            if (res is null) return null;

            using var mem = new MemoryStream();
            res.CopyTo(mem);
            var embedded = mem.ToArray();
            var embeddedHash = Sha256(embedded);

            var dir = Path.Combine(EfootballBot.Core.System.AppPaths.DataDir, "vision");
            var dst = Path.Combine(dir, "vision-svc.exe");
            if (File.Exists(dst) && Sha256(dst) == embeddedHash) return dst;

            Directory.CreateDirectory(dir);
            var tmp = dst + "." + Guid.NewGuid().ToString("N") + ".tmp";
            try
            {
                File.WriteAllBytes(tmp, embedded);
                try
                {
                    File.Move(tmp, dst, overwrite: true);
                }
                catch (IOException)
                {
                    // 旧版本侧车进程还锁着目标文件：本次先用旧文件，下次启动再替换
                }
            }
            finally
            {
                try { if (File.Exists(tmp)) File.Delete(tmp); } catch { }
            }
            return File.Exists(dst) ? dst : null;
        }
        catch (Exception ex)
        {
            LastError = ex.Message;
            return null;
        }
    }

    private static string Sha256(byte[] data) => Convert.ToHexString(SHA256.HashData(data));

    private static string Sha256(string path) => Sha256(File.ReadAllBytes(path));
}
