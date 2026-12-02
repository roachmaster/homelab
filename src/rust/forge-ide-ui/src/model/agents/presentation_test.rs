use super::*;

fn count(value: &str) -> Option<String> {
    Some(value.into())
}

#[test]
fn short_utc_ignores_fractional_noise_and_validates_calendar() {
    for timestamp in [
        "2026-11-19T19:21:30.938769Z",
        "2026-11-19T19:21:30+00:00",
        "2026-11-19T19:21:30.0+00:00",
    ] {
        assert_eq!(short_time(timestamp), "Nov 19, 19:21 UTC");
    }
    assert_eq!(short_time("2024-02-29T00:01:00Z"), "Feb 29, 00:01 UTC");
    for timestamp in [
        "",
        "2023-02-29T00:00:00Z",
        "2026-11-19T19:21:30+01:00",
        "2026-11-19T25:00:00Z",
        "invalid",
        "2026-11-19T19:21:30Z\n",
    ] {
        assert_eq!(short_time(timestamp), "Unknown");
    }
}

#[test]
fn relative_ages_use_epoch_and_exact_minute_hour_day_boundaries() {
    let epoch = "1970-01-01T00:00:00Z";
    assert_eq!(relative_time(epoch, 0), "<1m");
    assert_eq!(relative_time(epoch, 59_999), "<1m");
    assert_eq!(relative_time(epoch, 60_000), "1m ago");
    assert_eq!(relative_time(epoch, 120_000), "2m ago");
    assert_eq!(relative_time(epoch, 3_600_000), "1h ago");
    assert_eq!(relative_time(epoch, 10_800_000), "3h ago");
    assert_eq!(relative_time(epoch, 86_400_000), "Jan 1, 00:00 UTC");
    assert_eq!(relative_time(epoch, u64::MAX), "Jan 1, 00:00 UTC");
    assert_eq!(relative_time("1969-12-31T23:59:30Z", 0), "<1m");
    assert_eq!(relative_time("1970-01-01T00:00:01Z", 0), "Jan 1, 00:00 UTC");
    assert_eq!(
        relative_time("1970-01-01T00:00:00.000001Z", 0),
        "Jan 1, 00:00 UTC"
    );
    assert_eq!(relative_time("not a date", 0), "Unknown");
}

#[test]
fn relative_ages_cross_leap_day_and_fractional_boundaries() {
    let march = utc_parts("2024-03-01T00:00:00Z").unwrap();
    let march_ms = unix_millis(&march) as u64;
    assert_eq!(
        relative_time("2024-02-29T23:58:00+00:00", march_ms),
        "2m ago"
    );
    assert_eq!(relative_time("1970-01-01T00:00:00.123Z", 60_122), "<1m");
    assert_eq!(relative_time("1970-01-01T00:00:00.123Z", 60_123), "1m ago");
    assert_eq!(
        unix_millis(&utc_parts("2000-01-01T00:00:00Z").unwrap()),
        946_684_800_000
    );
    assert_eq!(
        unix_millis(&utc_parts("2024-03-01T00:00:00Z").unwrap()),
        1_709_251_200_000
    );
}

#[test]
fn compact_counters_round_decimal_digits_and_promote_unit_boundaries() {
    for (raw, expected) in [
        ("0", "0"),
        ("115", "115"),
        ("999", "999"),
        ("1000", "1k"),
        ("13123", "13.1k"),
        ("13238", "13.2k"),
        ("16599", "16.6k"),
        ("999949", "999.9k"),
        ("999950", "1m"),
        ("1000000000", "1b"),
        ("1000000000000", "1t"),
        ("9007199254740998", "9e15"),
        ("999999999999999", "1e15"),
        ("9999999999999999999999999999999999999999", "1e40"),
    ] {
        assert_eq!(compact_counter(&count(raw)), expected, "{raw}");
    }
}

#[test]
fn full_counters_retain_exact_wide_values_and_distinguish_zero_unknown() {
    assert_eq!(
        group_counter(&count("9007199254740998")),
        "9,007,199,254,740,998"
    );
    assert_eq!(
        group_counter(&count("1234567890123456789012345678901234567890")),
        "1,234,567,890,123,456,789,012,345,678,901,234,567,890"
    );
    assert_eq!(group_counter(&count("0000")), "0");
    assert_eq!(compact_counter(&None), "Unknown");
    assert_eq!(group_counter(&None), "Unknown");
    for raw in [
        "",
        "1.2",
        "-1",
        "1e6",
        "１２",
        "1\n",
        "12345678901234567890123456789012345678901",
    ] {
        assert_eq!(compact_counter(&count(raw)), "Unknown");
        assert_eq!(group_counter(&count(raw)), "Unknown");
    }
}

#[test]
fn model_names_are_not_repeated_and_custom_labels_survive() {
    assert_eq!(
        model_title("Gemini 4 Neon (High)", "Gemini 4 Neon (High)"),
        "Gemini 4 Neon (High)"
    );
    assert_eq!(
        model_title("Codex · GPT 6.1 Sol", "gpt-6.1-sol"),
        "GPT 6.1 Sol"
    );
    assert_eq!(model_title("gpt-6.1-sol", "gpt-6.1-sol"), "GPT 6.1 Sol");
    assert_eq!(
        model_title("My code reviewer", "gpt-6.1-sol"),
        "My code reviewer"
    );
    assert_eq!(model_title("", "gemini-native"), "gemini-native");
    assert_eq!(model_title("", ""), "Agent");
}
