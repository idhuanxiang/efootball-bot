namespace EfootballBot.Core.UI;

/// <summary>Fit one axis in physical pixels, with the WPF minimum in DIPs.</summary>
internal static class MonitorWorkAreaFit
{
    internal readonly record struct Axis(double MinimumDip, int Start, int Length);

    internal static Axis FitAxis(
        int workStart, int workLength, int windowStart, int windowLength,
        double designedMinimumDip, double scale)
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(workLength);
        if (!double.IsFinite(designedMinimumDip) || designedMinimumDip < 0)
            throw new ArgumentOutOfRangeException(nameof(designedMinimumDip));
        if (!double.IsFinite(scale) || scale <= 0)
            throw new ArgumentOutOfRangeException(nameof(scale));

        double designedPx = Math.Ceiling(designedMinimumDip * scale);
        int minimumPx = (int)Math.Clamp(designedPx, 0, workLength);
        int length = Math.Clamp(windowLength, Math.Max(1, minimumPx), workLength);
        // Negative monitor coordinates and top/left taskbars are ordinary cases.
        long maxStart = (long)workStart + workLength - length;
        int start = (int)Math.Min(Math.Clamp((long)windowStart, workStart, maxStart), int.MaxValue);
        double minimumDip = designedPx > workLength ? workLength / scale : designedMinimumDip;
        return new Axis(minimumDip, start, length);
    }
}
