namespace EfootballBot.Core.Capture;

// Minimal type required by the linked C edition ImageScaling kernel; no capture API.
public sealed record FrameData(byte[] Bgra, int Width, int Height, long TimestampMs);
