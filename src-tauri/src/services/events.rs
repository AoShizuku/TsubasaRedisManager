pub fn summarize_args(command: &str, args: &[String]) -> String {
    let upper = command.trim().to_ascii_uppercase();
    if upper == "AUTH" {
        return "***".into();
    }

    let sensitive_positions = sensitive_positions(&upper, args);
    args.iter()
        .enumerate()
        .map(|(index, arg)| summarize_arg(&upper, args, index, arg, &sensitive_positions))
        .collect::<Vec<_>>()
        .join(" ")
}

fn summarize_arg(
    command: &str,
    args: &[String],
    index: usize,
    arg: &str,
    sensitive_positions: &[bool],
) -> String {
    if sensitive_positions.get(index).copied().unwrap_or(false) {
        return "***".into();
    }

    if command == "ACL" && is_acl_setuser(args) {
        summarize_acl_setuser_token(arg)
    } else {
        summarize_string(arg)
    }
}

fn sensitive_positions(command: &str, args: &[String]) -> Vec<bool> {
    let mut positions = vec![false; args.len()];
    match command {
        "HELLO" => mark_hello_auth(args, &mut positions),
        "CONFIG" => mark_config_set_password(args, &mut positions),
        "MIGRATE" => mark_migrate_auth(args, &mut positions),
        _ => {}
    }
    positions
}

fn mark_hello_auth(args: &[String], positions: &mut [bool]) {
    for index in 0..args.len() {
        if string_arg_eq(args, index, "AUTH") && index + 2 < args.len() {
            positions[index + 2] = true;
        }
    }
}

fn mark_config_set_password(args: &[String], positions: &mut [bool]) {
    if args.len() >= 3
        && string_arg_eq(args, 0, "SET")
        && string_arg(args, 1).is_some_and(is_password_config_name)
    {
        positions[2] = true;
    }
}

fn mark_migrate_auth(args: &[String], positions: &mut [bool]) {
    for index in 0..args.len() {
        if string_arg_eq(args, index, "AUTH") && index + 1 < args.len() {
            positions[index + 1] = true;
        } else if string_arg_eq(args, index, "AUTH2") && index + 2 < args.len() {
            positions[index + 2] = true;
        }
    }
}

fn is_acl_setuser(args: &[String]) -> bool {
    string_arg_eq(args, 0, "SETUSER")
}

fn summarize_acl_setuser_token(value: &str) -> String {
    if value.starts_with('>') {
        ">***".into()
    } else if value.starts_with('<') {
        "<***".into()
    } else if value.starts_with('#') {
        "#***".into()
    } else {
        summarize_string(value)
    }
}

fn summarize_string(value: &str) -> String {
    if value.len() > 100 {
        let mut end = 100;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &value[..end])
    } else {
        value.to_string()
    }
}

fn string_arg(args: &[String], index: usize) -> Option<&str> {
    args.get(index).map(String::as_str)
}

fn string_arg_eq(args: &[String], index: usize, expected: &str) -> bool {
    string_arg(args, index).is_some_and(|value| value.trim().eq_ignore_ascii_case(expected))
}

fn is_password_config_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.contains("pass") || lower.contains("auth")
}

#[cfg(test)]
mod tests {
    use super::summarize_args;
    #[test]
    fn masks_auth_arguments() {
        let args = vec!["secret".into()];
        assert_eq!(summarize_args("AUTH", &args), "***");
    }

    #[test]
    fn masks_auth_arguments_case_and_whitespace_insensitively() {
        let args = vec!["secret".into()];
        assert_eq!(summarize_args("  aUtH  ", &args), "***");
    }

    #[test]
    fn masks_hello_auth_password() {
        let args = vec!["3".into(), "AUTH".into(), "default".into(), "secret".into()];
        assert_eq!(summarize_args("HELLO", &args), "3 AUTH default ***");
    }

    #[test]
    fn masks_acl_setuser_password_tokens() {
        let args = vec![
            "SETUSER".into(),
            "alice".into(),
            ">secret".into(),
            "<old-secret".into(),
            "#hash".into(),
            "+get".into(),
        ];
        assert_eq!(
            summarize_args("ACL", &args),
            "SETUSER alice >*** <*** #*** +get"
        );
    }

    #[test]
    fn masks_config_password_values() {
        let requirepass = vec!["SET".into(), "requirepass".into(), "secret".into()];
        let masterauth = vec!["SET".into(), "masterauth".into(), "replica-secret".into()];

        assert_eq!(
            summarize_args("CONFIG", &requirepass),
            "SET requirepass ***"
        );
        assert_eq!(summarize_args("CONFIG", &masterauth), "SET masterauth ***");
    }

    #[test]
    fn masks_migrate_auth_passwords() {
        let auth = vec![
            "127.0.0.1".into(),
            "6379".into(),
            "k".into(),
            "0".into(),
            "5000".into(),
            "AUTH".into(),
            "secret".into(),
        ];
        let auth2 = vec![
            "127.0.0.1".into(),
            "6379".into(),
            "k".into(),
            "0".into(),
            "5000".into(),
            "AUTH2".into(),
            "default".into(),
            "secret".into(),
        ];

        assert_eq!(
            summarize_args("MIGRATE", &auth),
            "127.0.0.1 6379 k 0 5000 AUTH ***"
        );
        assert_eq!(
            summarize_args("MIGRATE", &auth2),
            "127.0.0.1 6379 k 0 5000 AUTH2 default ***"
        );
    }

    #[test]
    fn truncates_long_utf8_string_arguments_without_panicking() {
        let args = vec!["中".repeat(34)];
        assert_eq!(
            summarize_args("SET", &args),
            format!("{}...", "中".repeat(33))
        );
    }
}
