#[cfg(test)]
mod cli_validation_tests {
    use super::{validate_cli_flags, Cli, Commands, VERSION_WITH_BUILD_DATE};
    use clap::Parser;
    use std::path::Path;

#[test]
fn test_validate_cli_flags_combinations() {
    let check = |cli: &Cli| validate_cli_flags(cli).err();

    // Valid invocations
    let cli = Cli::try_parse_from(["dusky"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "inspect", "fixture"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "--provider", "local", "inspect"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "-p", "inspect the fixture"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "--file", "task.md"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "--task", "T14"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "--watch"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "--flow", "T14"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from([
        "dusky",
        "--flow",
        "T14",
        "--db",
        "/tmp/dusky.db",
        "--run-id",
        "run-T14-12345",
    ])
    .unwrap();
    assert_eq!(check(&cli), None);
    assert_eq!(cli.db.as_deref(), Some(Path::new("/tmp/dusky.db")));
    assert_eq!(cli.run_id.as_deref(), Some("run-T14-12345"));

    let cli = Cli::try_parse_from(["dusky", "list"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "--provider-timeout", "120"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "--timeout", "0"]).unwrap();
    assert_eq!(check(&cli), None);

    // Invalid timeout invocation
    let cli = Cli::try_parse_from(["dusky", "--provider-timeout", "invalid"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("invalid provider timeout 'invalid': must be a positive integer in seconds (or 0 to disable)")
    );

    let cli = Cli::try_parse_from(["dusky", "--timeout", "-10"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("invalid provider timeout '-10': must be a positive integer in seconds (or 0 to disable)")
    );

    let cli =
        Cli::try_parse_from(["dusky", "--provider-timeout", &u64::MAX.to_string()]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("invalid provider timeout '18446744073709551615': duration exceeds monotonic clock limit")
    );

    // Valid watch interval invocations
    let cli = Cli::try_parse_from(["dusky", "--watch", "--watch-interval", "60"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "watch", "--watch-interval", "60"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "--watch-pause", "10", "--watch"]).unwrap();
    assert_eq!(check(&cli), None);

    // Invalid watch interval invocations
    let cli = Cli::try_parse_from(["dusky", "--watch-interval", "60"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use --watch-interval without --watch or watch subcommand")
    );

    // Flow watch invocations
    let cli = Cli::try_parse_from(["dusky", "--watch", "--flow"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "--watch", "--flow", "all"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "flow", "all", "--watch"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "flow", "--all", "--watch"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "flow", "--watch"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli =
        Cli::try_parse_from(["dusky", "flow", "--watch", "--watch-interval", "45"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "--watch", "--flow", "T14"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use --watch with --flow for a specific task")
    );

    let cli = Cli::try_parse_from(["dusky", "flow", "T14", "--watch"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use --watch with flow for a specific task")
    );

    let cli = Cli::try_parse_from(["dusky", "--watch", "--watch-interval", "0"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("invalid watch interval '0': duration must be at least 1 second to prevent busy looping")
    );

    let cli = Cli::try_parse_from(["dusky", "--watch", "--watch-interval", "-5"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("invalid watch interval '-5': must be a positive integer in seconds (minimum 1)")
    );

    let cli = Cli::try_parse_from(["dusky", "--watch", "--watch-interval", "abc"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("invalid watch interval 'abc': must be a positive integer in seconds (minimum 1)")
    );

    let cli = Cli::try_parse_from([
        "dusky",
        "--watch",
        "--watch-interval",
        &u64::MAX.to_string(),
    ])
    .unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("invalid watch interval '18446744073709551615': duration exceeds monotonic clock limit")
    );

    // Conflicting positional invocations
    let cli = Cli::try_parse_from(["dusky", "-p", "flag", "positional"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use positional prompt arguments with -p/--prompt")
    );

    let cli = Cli::try_parse_from(["dusky", "--file", "task.md", "positional"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use positional prompt arguments with --file or --task")
    );

    let cli = Cli::try_parse_from(["dusky", "--task", "T14", "positional"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use positional prompt arguments with --file or --task")
    );

    let cli = Cli::try_parse_from(["dusky", "--watch", "positional"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use positional prompt arguments with --watch")
    );

    let cli = Cli::try_parse_from(["dusky", "--default-task", "positional"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use positional prompt arguments with --default-task")
    );

    let cli = Cli::try_parse_from(["dusky", "--flow", "T14", "positional"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use positional prompt arguments with --flow")
    );

    let mut cli = Cli::try_parse_from(["dusky", "inspect"]).unwrap();
    cli.command = Some(Commands::List);
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use positional prompt arguments with subcommands")
    );

    // Conflicting -p invocations
    let cli = Cli::try_parse_from(["dusky", "-p", "spec", "--file", "task.md"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use --file with -p/--prompt")
    );

    let cli = Cli::try_parse_from(["dusky", "-p", "spec", "--watch"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use --watch with -p/--prompt")
    );

    let cli = Cli::try_parse_from(["dusky", "-p", "spec", "--default-task"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use --default-task with -p/--prompt")
    );

    let cli = Cli::try_parse_from(["dusky", "--file", "task.md", "doc"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use --file, --task, or prompt arguments with doc subcommand")
    );

    let cli = Cli::try_parse_from(["dusky", "serve"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "serve", "-d"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "serve", "-i"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "serve", "-d", "-i"]).unwrap();
    assert_eq!(
        check(&cli).as_deref(),
        Some("cannot use both --daemon (-d) and --interactive (-i) with serve subcommand")
    );

    let cli = Cli::try_parse_from(["dusky", "stop"]).unwrap();
    assert_eq!(check(&cli), None);

    let cli = Cli::try_parse_from(["dusky", "version"]).unwrap();
    assert_eq!(check(&cli), None);
}

#[test]
fn test_version_with_build_date_format() {
    let build_date = env!("DUSKY_BUILD_DATE");
    assert!(
        build_date.ends_with('Z'),
        "DUSKY_BUILD_DATE must end with 'Z', got {build_date}"
    );
    assert!(
        build_date.contains('T'),
        "DUSKY_BUILD_DATE must contain 'T', got {build_date}"
    );
    let parts: Vec<&str> = build_date.split('T').collect();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].len(), 10, "Date part must be YYYY-MM-DD");
    assert_eq!(parts[1].len(), 9, "Time part must be HH:MM:SSZ");
    assert!(VERSION_WITH_BUILD_DATE.contains(env!("CARGO_PKG_VERSION")));
    assert!(VERSION_WITH_BUILD_DATE.contains(build_date));
}

}
