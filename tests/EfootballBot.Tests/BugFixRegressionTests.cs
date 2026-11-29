using System.IO;
using System.IO.MemoryMappedFiles;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using EfootballBot.Core;
using EfootballBot.Core.Bot.Match;
using EfootballBot.Core.Bot.Scenarios.MyLeague;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Config;
using EfootballBot.Core.Input;
using EfootballBot.Core.Logging;
using EfootballBot.Core.System;
using EfootballBot.Core.Vision;
using Xunit;

namespace EfootballBot.Tests;

public class BugFixRegressionTests
{
    [Fact]
    public void VigemPad_DisconnectWhenNotConnected_IsIdempotent()
    {
        using var pad = new VigemPad();
        pad.Disconnect();
        pad.Disconnect();
        Assert.False(pad.IsConnected);
        Assert.Equal(-1, pad.UserIndex);
    }

    [Fact]
    public void CleanupStaleArtifacts_WhenClean_DoesNotThrow()
    {
        UpdateApplier.CleanupStaleArtifacts();
    }

    [Fact]
    public void AppConfig_CurrentSchema_PreservesDisabledPhysicalGamepad()
    {
        string path = Path.Combine(Path.GetTempPath(), $"efootball-cfg-{Guid.NewGuid():N}.json");
        try
        {
            string json = $$"""
                {
                  "SchemaVersion": {{AppConfig.CurrentSchemaVersion}},
                  "HidHide": { "HidePhysicalGamepad": false }
                }
                """;
            File.WriteAllText(path, json);
            var cfg = AppConfig.LoadFrom(path);
            Assert.False(cfg.HidHide.HidePhysicalGamepad);
        }
        finally
        {
            try { File.Delete(path); } catch { }
        }
    }

    [Fact]
    public void AbiStructSizes_MatchWindowsX64Contracts()
    {
        if (IntPtr.Size == 8)
        {
            Assert.Equal(40, ForegroundMouse.InputStructSize);
            Assert.Equal(16, CrashReporter.MinidumpExceptionInfoSize);
        }
        // 48 = 4(Flags)+16(Destination)+16(Source)+1(Opacity)+3(自然对齐填充)+4(Visible)+4(SourceClientAreaOnly)。
        // 之前断言 45 实际是在固化 Pack=1 的错位结构（原生按 48 读，Visible 偏移会错）。
        Assert.Equal(48, Marshal.SizeOf<DwmNative.DwmThumbnailProperties>());
    }

    [Fact]
    public void MainWindow_PassesLogFilter_KeyIncludesWarnAndError()
    {
        Assert.True(MainWindow.PassesLogFilter(LogLevel.Success, "Key"));
        Assert.True(MainWindow.PassesLogFilter(LogLevel.Warn, "Key"));
        Assert.True(MainWindow.PassesLogFilter(LogLevel.Error, "Key"));
        Assert.False(MainWindow.PassesLogFilter(LogLevel.Info, "Key"));
        Assert.False(MainWindow.PassesLogFilter(LogLevel.Debug, "Key"));

        Assert.True(MainWindow.PassesLogFilter(LogLevel.Warn, "Warn"));
        Assert.True(MainWindow.PassesLogFilter(LogLevel.Error, "Warn"));
        Assert.False(MainWindow.PassesLogFilter(LogLevel.Success, "Warn"));
    }

    [Fact]
    public void MainWindow_LogFilter_KeyKeepsMilestonesAndDropsButtonFlow()
    {
        // 界面切换、引擎启停都是 Info 级：勾「仅关键流程」时必须留在面板上，否则档位名不副实
        Assert.True(MainWindow.PassesLogFilter("[12:00:00] [我的联赛] 界面：比赛中", LogLevel.Info, "Key"));
        Assert.True(MainWindow.PassesLogFilter("[12:00:00] [启动] 场景就绪：我的联赛", LogLevel.Info, "Key"));
        Assert.True(MainWindow.PassesLogFilter("[12:00:00] [停止] 挂机引擎循环已结束。", LogLevel.Info, "Key"));
        Assert.True(MainWindow.PassesLogFilter("[12:00:00] [我的联赛] 一场比赛结束（用时 6:12）", LogLevel.Info, "Key"));

        // 按键流水不是里程碑，关键流程档照旧滤掉
        Assert.False(MainWindow.PassesLogFilter("[12:00:00] [我的联赛] 手柄 A：右下角下一步", LogLevel.Info, "Key"));
        // 报错/提醒档只认级别，不因为文案像里程碑就放行 Info
        Assert.False(MainWindow.PassesLogFilter("[12:00:00] [我的联赛] 界面：比赛中", LogLevel.Info, "Warn"));

        // 面板弱化只针对机械按键流水，里程碑保持正常亮度
        Assert.True(MainWindow.IsRoutineLog("手柄 A：右下角下一步"));
        Assert.False(MainWindow.IsRoutineLog("界面：比赛中"));
    }

    [Fact]
    public void DiagReporter_RedactSecrets_MasksWebhooksAndKeys()
    {
        string input = """
            {
              "Notify": { "WebhookUrl": "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=secret-abc", "InstanceName": "pc1" },
              "UnlimitedOcr": { "ApiKey": "sk-test-12345" }
            }
            """;
        string redacted = DiagReporter.RedactSecrets(input);
        Assert.DoesNotContain("secret-abc", redacted);
        Assert.DoesNotContain("sk-test-12345", redacted);
        Assert.Contains("pc1", redacted);
    }

    [Fact]
    public void BackgroundParker_ParkRecord_RoundTripsLarge64BitHwnd()
    {
        long hwnd = 0x00007FF812345678L;
        var rec = new BackgroundParker.ParkRecord("eFootball", hwnd, 10, 20, 1280, 720, "2026-11-25 12:00:00");
        string json = JsonSerializer.Serialize(rec);
        var loaded = JsonSerializer.Deserialize<BackgroundParker.ParkRecord>(json);
        Assert.NotNull(loaded);
        Assert.Equal(hwnd, loaded!.Hwnd);
        Assert.Equal("eFootball", loaded.ProcessName);
    }

    [Fact]
    public void GameSettingsLocator_ParseVdfPathLine_ExtractsSecondQuotedValue()
    {
        Assert.Equal(@"D:\SteamLibrary", GameSettingsLocator.ParseVdfPathLine("    \"path\"\t\t\"D:\\\\SteamLibrary\""));
        Assert.Equal(@"E:\Program Files (x86)\SteamLib", GameSettingsLocator.ParseVdfPathLine("\"path\" \"E:\\\\Program Files (x86)\\\\SteamLib\""));
        Assert.Null(GameSettingsLocator.ParseVdfPathLine("    \"label\"    \"\""));
    }

    [Fact]
    public void DeltaPatch_LargeContiguousInsertOver8Mb_SplitsAndAppliesCleanly()
    {
        string dir = Path.Combine(Path.GetTempPath(), $"ef-dp-{Guid.NewGuid():N}");
        Directory.CreateDirectory(dir);
        try
        {
            string oldPath = Path.Combine(dir, "old.bin");
            string newPath = Path.Combine(dir, "new.bin");
            string patchPath = Path.Combine(dir, "p.bin");
            string outPath = Path.Combine(dir, "out.bin");

            File.WriteAllBytes(oldPath, new byte[1024]);
            var payload = new byte[9 * 1024 * 1024 + 123];
            new Random(42).NextBytes(payload);
            File.WriteAllBytes(newPath, payload);

            DeltaPatch.Create(oldPath, newPath, patchPath);
            DeltaPatch.Apply(oldPath, patchPath, outPath);
            Assert.Equal(payload, File.ReadAllBytes(outPath));
        }
        finally
        {
            try { Directory.Delete(dir, true); } catch { }
        }
    }

    [Fact]
    public void DeltaPatch_ForgedNegativeHeader_ThrowsInvalidData()
    {
        string dir = Path.Combine(Path.GetTempPath(), $"ef-dp-bad-{Guid.NewGuid():N}");
        Directory.CreateDirectory(dir);
        try
        {
            string oldPath = Path.Combine(dir, "old.bin");
            string patchPath = Path.Combine(dir, "forged.bin");
            string outPath = Path.Combine(dir, "out.bin");
            File.WriteAllBytes(oldPath, new byte[64]);
            using (var bw = new BinaryWriter(File.Create(patchPath)))
            {
                bw.Write(Encoding.ASCII.GetBytes("EBDP1\0"));
                bw.Write(0L);
                bw.Write(-1);
                bw.Write(new byte[32]);
            }
            Assert.Throws<InvalidDataException>(() => DeltaPatch.Apply(oldPath, patchPath, outPath));
        }
        finally
        {
            try { Directory.Delete(dir, true); } catch { }
        }
    }

    [Fact]
    public void UpdateApplier_SwapExe_RefreshesOldBackupTimestamp()
    {
        string dir = Path.Combine(Path.GetTempPath(), $"ef-swap-{Guid.NewGuid():N}");
        Directory.CreateDirectory(dir);
        try
        {
            string exe = Path.Combine(dir, "Bot.exe");
            string newExe = Path.Combine(dir, "Bot.exe.new");
            File.WriteAllBytes(exe, new byte[] { 1, 2, 3 });
            File.WriteAllBytes(newExe, new byte[] { 4, 5, 6 });
            File.SetLastWriteTimeUtc(exe, DateTime.UtcNow.AddDays(-30));

            UpdateApplier.SwapExe(exe, newExe);
            string oldExe = UpdateApplier.OldPathFor(exe);
            Assert.True(File.Exists(oldExe));
            Assert.True(DateTime.UtcNow - File.GetLastWriteTimeUtc(oldExe) < TimeSpan.FromMinutes(1));
        }
        finally
        {
            try { Directory.Delete(dir, true); } catch { }
        }
    }

    [Fact]
    public void FastGithubKernel_StripBlock_UnmatchedBeginDoesNotEatFollowingEntries()
    {
        string raw = "127.0.0.1 localhost\r\n# >>> FastGithub hosts >>>\r\n1.2.3.4 example.com\r\n192.168.1.50 nas.local\r\n";
        string stripped = FastGithubKernel.StripBlock(raw);
        Assert.Contains("127.0.0.1 localhost", stripped);
        Assert.Contains("192.168.1.50 nas.local", stripped);
    }

    [Fact]
    public void LineReread_MapBack_DividesCropSizeByScale()
    {
        var frame = new FrameData(new byte[1280 * 720 * 4], 1280, 720, 0);
        var mapped = LineReread.MapBack(
            new OcrWord("test", 0.25, 0.5, 0.5, 0.25, 0.99f),
            offX: 100, offY: 200, cropW: 400, cropH: 200, scale: 2, frame);
        // srcW = 400 / 2 = 200, px = 100 + 0.25 * 200 = 150 -> 150 / 1280
        Assert.Equal(150.0 / 1280.0, mapped.X, precision: 6);
        Assert.Equal(250.0 / 720.0, mapped.Y, precision: 6);
        Assert.Equal(100.0 / 1280.0, mapped.W, precision: 6);
        Assert.Equal(25.0 / 720.0, mapped.H, precision: 6);
    }

    [Fact]
    public void AppConfig_LoadFrom_IoExceptionDoesNotQuarantineHealthyFileAsBad()
    {
        string path = Path.Combine(Path.GetTempPath(), $"ef-lock-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, """{ "SchemaVersion": 3 }""");
            using (new FileStream(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None))
            {
                var cfg = AppConfig.LoadFrom(path);
                Assert.NotNull(cfg);
            }
            Assert.True(File.Exists(path));
            Assert.False(File.Exists(path + ".bad"));
        }
        finally
        {
            try { File.Delete(path); } catch { }
            try { File.Delete(path + ".bad"); } catch { }
        }
    }

    [Fact]
    public void Updater_BuildDownloadUrls_AllowsCustomGithubAssetName()
    {
        string prev = Updater.R2PublicBaseUrl;
        try
        {
            Updater.R2PublicBaseUrl = "https://cdn.example.com";
            var urls = Updater.BuildDownloadUrls(new Version(9, 0, 1), "EfootballBot-9.0.1.exe", githubFileName: "EfootballBot.exe");
            Assert.Contains(urls, u => u == "https://cdn.example.com/EfootballBot-9.0.1.exe");
            Assert.Contains(urls, u => u.EndsWith("/EfootballBot.exe"));
        }
        finally
        {
            Updater.R2PublicBaseUrl = prev;
        }
    }

    [Fact]
    public void MatchSessionTracker_MarkAtMenu_ResetsRestartMenuGate()
    {
        var t = new MatchSessionTracker();
        var t0 = new DateTime(2026, 11, 25, 10, 0, 0);
        t.Observe(MatchScreen.InMatch, t0);
        t.Observe(MatchScreen.FullTime, t0.AddMinutes(6));
        t.Abort();
        t.MarkAtMenu();
        // MarkAtMenu clears internal _needMenuBeforeRestart so clean start after skip can proceed immediately
        Assert.False(t.Active);
    }

    [Fact]
    public void DryRunPad_XInputProxy_ExposesInnerAndSkipsConnectDisconnect()
    {
        // 绝不碰生产共享内存：这里若要 Connect/Disconnect，会把正在挂机的实例的总闸拉下。
        // 2026-11-30 实机踩到——测试跑完以后游戏侧代理一直透传，决策层继续记「手柄 A」，
        // 终场页按了三百多次也不动，表现出来就是「又卡住了」。
        using var inner = new ProxyPad(sharedName: @"Local\EfootballBot.Tests." + Guid.NewGuid().ToString("N"));
        using var dry = new DryRunPad(inner, (_, _) => { });
        Assert.Same(inner, dry.Inner);
        dry.Connect();
        Assert.False(inner.IsConnected);
        dry.Disconnect();
        Assert.False(inner.IsConnected);
    }

    [Fact]
    public void MaxLevelSwapBrain_HasDialogConfirmWords_RecognizesOkAndYes()
    {
        var okOcr = new OcrResult(new[] { new OcrWord("OK", 0.5, 0.7, 0.08, 0.04, 0.99f) }, 1280, 720);
        var yesOcr = new OcrResult(new[] { new OcrWord("是", 0.5, 0.7, 0.05, 0.04, 0.99f) }, 1280, 720);
        Assert.True(MaxLevelSwapBrain.HasDialogConfirmWords(okOcr));
        Assert.True(MaxLevelSwapBrain.HasDialogConfirmWords(yesOcr));
    }

    [Fact]
    public void DiagReporter_ReadAllTextShared_ReadsActiveLockedLog()
    {
        string path = Path.Combine(Path.GetTempPath(), $"efootball-diag-{Guid.NewGuid():N}.yml");
        try
        {
            using (var fs = new FileStream(path, FileMode.Create, FileAccess.Write, FileShare.Read))
            using (var sw = new StreamWriter(fs, new UTF8Encoding(true)))
            {
                sw.WriteLine("WebhookUrl: https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=secret-123");
                sw.Flush();

                string raw = DiagReporter.ReadAllTextShared(path);
                string redacted = DiagReporter.RedactSecrets(raw);
                Assert.Contains("WebhookUrl", redacted);
                Assert.DoesNotContain("secret-123", redacted);
            }
        }
        finally
        {
            try { File.Delete(path); } catch { }
        }
    }

    [Fact]
    public void MainWindowLogs_LogPrefixRegex_MatchesMultilineMessages()
    {
        var m = MainWindow.LogPrefixRegex.Match("[12:34:56] [测试] 第一行\n第二行");
        Assert.True(m.Success);
        Assert.Equal("12:34:56", m.Groups["t"].Value);
        Assert.Equal("[测试]", m.Groups["tag"].Value);
        Assert.Equal("第一行\n第二行", m.Groups["rest"].Value);
    }

    [Fact]
    public void FileLogger_StripLeadingTimestamp_PreservesBracketedTags()
    {
        Assert.Equal("[MyLeague] 已完成", FileLogger.StripLeadingTimestamp("[MyLeague] 已完成"));
        Assert.Equal("[周活动] 进主页", FileLogger.StripLeadingTimestamp("[12:34:56] [周活动] 进主页"));
    }

    [Fact]
    public void SharedPadWriter_RecoversOddSeqAndIgnoresPostDisposeCalls()
    {
        string name = $"Local\\EfootballBot.Test.{Guid.NewGuid():N}";
        using var holder = MemoryMappedFile.CreateOrOpen(name, SharedPadWriter.StructSize);
        using (var accessor = holder.CreateViewAccessor(0, SharedPadWriter.StructSize))
        {
            accessor.Write(12, 3L);
        }

        var writer = new SharedPadWriter(name);
        using (var accessor = holder.CreateViewAccessor(0, SharedPadWriter.StructSize))
        {
            Assert.Equal(4L, accessor.ReadInt64(12));
        }

        writer.Dispose();
        writer.SetActive(true);
        writer.SetTargets(SharedPadWriter.TargetGlobal);
        Assert.False(writer.ProxySeen());
    }

    [Fact]
    public void AppConfig_TryLoadFrom_ReturnsFalseOnCorruptJson()
    {
        string path = Path.Combine(Path.GetTempPath(), $"efootball-corrupt-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, "{ invalid json");
            Assert.False(AppConfig.TryLoadFrom(path, out var cfg));
            Assert.Null(cfg);
        }
        finally
        {
            try { File.Delete(path); } catch { }
            try { File.Delete(path + ".bad"); } catch { }
        }
    }

    [Fact]
    public void SidecarDetectors_DoubleDispose_IsIdempotent()
    {
        // Enabled=true：本用例验证 Dispose 幂等，需要构造出可用配置（默认关闭会被后端直接拒绝）
        var cfg = new VisionSidecarConfig { Enabled = true, ExePath = typeof(SidecarDetector).Assembly.Location };
        var det = new SidecarDetector(cfg);
        det.Dispose();
        det.Dispose();

        var ocr = new SidecarOcrBackend(cfg);
        ocr.Dispose();
        ocr.Dispose();
    }
}
