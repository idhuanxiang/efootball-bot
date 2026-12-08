using System.Buffers.Binary;
using System.Text.Json;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Vision;
using Sdcb.SimdPaddleOCR;

// Private, versioned pipe protocol, no sockets or user-visible CLI.
// Server sends magic after models load. Each request is w/h/packed BGRA (u32 LE).
// Response is byte length (u32 LE) then one bounded UTF-8 array of words.
const int MaxFrameBytes = 64 * 1024 * 1024;
const int MaxResponseBytes = 1024 * 1024;
if (args.Length != 3 || args[1] is not ("small" or "tiny")
    || !int.TryParse(args[2], out int detLimit) || detLimit < 0 || detLimit > 8192)
    return 2;

using var input = Console.OpenStandardInput();
using var output = Console.OpenStandardOutput();
Console.SetOut(Console.Error); // Keep package diagnostics out of the binary protocol.
try
{
    string models = args[0];
    string tier = args[1];
    string family = tier == "tiny" ? "v6_tiny" : "v6";
    var defaults = new PaddleOcrDetectorOptions();
    using var ocr = PaddleOcrAll.Load(
        Path.Combine(models, family, $"PP-OCRv6_det_{tier}.onnx"),
        Path.Combine(models, "v5", "ch_PP-LCNet_x0_25_textline_ori_cls_mobile.onnx"),
        Path.Combine(models, family, $"PP-OCRv6_rec_{tier}.onnx"),
        Path.Combine(models, family, $"ppocrv6_{tier}_dict.txt"),
        new PaddleOcrOptions
        {
            UseDirectionClassification = false,
            Detector = new PaddleOcrDetectorOptions
            {
                Backend = OcrBackend.Cpu,
                BitmapThreshold = defaults.BitmapThreshold,
                BoxThreshold = defaults.BoxThreshold,
                UnclipRatio = defaults.UnclipRatio,
                UseDilation = defaults.UseDilation,
                LimitSideLength = detLimit == 0 ? defaults.LimitSideLength : detLimit,
            },
            Classifier = new() { Backend = OcrBackend.Cpu },
            Recognizer = new() { Backend = OcrBackend.Cpu },
        });

    output.Write("SPD1"u8);
    output.Flush();
    byte[] pixels = [];
    Span<byte> header = stackalloc byte[8];
    while (true)
    {
        int n = input.ReadAtLeast(header, header.Length, false);
        if (n == 0)
            break;
        if (n != header.Length)
            return 3;
        int w = BinaryPrimitives.ReadInt32LittleEndian(header);
        int h = BinaryPrimitives.ReadInt32LittleEndian(header[4..]);
        long size = (long)w * h * 4;
        if (w < 1 || h < 1 || w > 8192 || h > 8192 || size > MaxFrameBytes)
            return 3;
        if (pixels.Length != (int)size)
            pixels = new byte[(int)size];
        input.ReadExactly(pixels);

        var frame = ImageScaling.DownscaleBilinear(new FrameData(pixels, w, h, 0), 1920);
        w = frame.Width;
        h = frame.Height;
        var result = ocr.Run(frame.Bgra, w, h, w * 4, ImagePixelFormat.Bgra32);
        var words = new List<Word>(result.Lines.Length);
        foreach (var line in result.Lines)
        {
            if (string.IsNullOrWhiteSpace(line.Text) || !float.IsFinite(line.RecognitionScore))
                continue;
            var b = line.Box;
            float minX = Math.Min(Math.Min(b.X1, b.X2), Math.Min(b.X3, b.X4));
            float maxX = Math.Max(Math.Max(b.X1, b.X2), Math.Max(b.X3, b.X4));
            float minY = Math.Min(Math.Min(b.Y1, b.Y2), Math.Min(b.Y3, b.Y4));
            float maxY = Math.Max(Math.Max(b.Y1, b.Y2), Math.Max(b.Y3, b.Y4));
            words.Add(new(
                OcrLexiconCorrector.CorrectRaw(line.Text, line.RecognitionScore),
                Math.Clamp(minX / w, 0, 1), Math.Clamp(minY / h, 0, 1),
                Math.Clamp((maxX - minX) / w, 0, 1), Math.Clamp((maxY - minY) / h, 0, 1),
                line.RecognitionScore));
        }

        var payload = JsonSerializer.SerializeToUtf8Bytes(words);
        if (payload.Length > MaxResponseBytes)
            return 4;
        BinaryPrimitives.WriteInt32LittleEndian(header, payload.Length);
        output.Write(header[..4]);
        output.Write(payload);
        output.Flush();
    }
    return 0;
}
catch (Exception e)
{
    Console.Error.WriteLine(e.Message);
    return 1;
}

record Word(string text, float x, float y, float w, float h, float score);
