fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let output = std::process::Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let days = secs / 86400;
            let day_secs = secs % 86400;
            let hour = day_secs / 3600;
            let minute = (day_secs % 3600) / 60;
            let second = day_secs % 60;
            // Approximate calendar calculation from epoch days
            let mut y = 1970;
            let mut rem_days = days;
            loop {
                let leap = (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0);
                let days_in_year = if leap { 366 } else { 365 };
                if rem_days < days_in_year {
                    break;
                }
                rem_days -= days_in_year;
                y += 1;
            }
            let leap = (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0);
            let month_days = [
                31,
                if leap { 29 } else { 28 },
                31,
                30,
                31,
                30,
                31,
                31,
                30,
                31,
                30,
                31,
            ];
            let mut m = 1;
            for &md in &month_days {
                if rem_days < md {
                    break;
                }
                rem_days -= md;
                m += 1;
            }
            let d = rem_days + 1;
            format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
        });
    println!("cargo:rustc-env=DUSKY_BUILD_DATE={output}");
    println!("cargo:rustc-env=DUSKY_BUILD_TIMESTAMP={output}");
}
