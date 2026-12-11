namespace Seiri.Core;

/// <summary>
/// A calendar day in the machine's local zone. Gallery groups use this day, and date filters
/// compare the same day as a UTC instant range.
/// </summary>
public static class LocalDay
{
    public static DateTime CalendarDate(DateTimeOffset value) => value.ToLocalTime().Date;

    public static DateTimeOffset AtLocalMidnight(DateTime calendarDay)
    {
        var day = WallClock(calendarDay);
        return new DateTimeOffset(day, TimeZoneInfo.Local.GetUtcOffset(day));
    }

    public static (DateTime StartUtc, DateTime EndUtc) UtcBounds(DateTime calendarDay)
    {
        var day = WallClock(calendarDay);
        return (ToUtc(day), ToUtc(day.AddDays(1)));
    }

    private static DateTime WallClock(DateTime calendarDay) =>
        DateTime.SpecifyKind(calendarDay.Date, DateTimeKind.Unspecified);

    private static DateTime ToUtc(DateTime unspecifiedLocal)
    {
        var offset = TimeZoneInfo.Local.GetUtcOffset(unspecifiedLocal);
        return new DateTimeOffset(unspecifiedLocal, offset).UtcDateTime;
    }
}
