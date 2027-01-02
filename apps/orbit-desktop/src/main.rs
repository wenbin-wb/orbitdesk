#[derive(Debug, PartialEq, Eq)]
enum McpArgs {
    Help,
    Run {
        data_dir: Option<std::path::PathBuf>,
    },
}

fn parse_mcp_args(arguments: &[String]) -> Result<McpArgs, String> {
    if arguments
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        return Ok(McpArgs::Help);
    }
    let mut data_dir = None;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--data-dir" => {
                let Some(value) = arguments.get(index + 1) else {
                    return Err("--data-dir 缺少目录参数".to_owned());
                };
                data_dir = Some(std::path::PathBuf::from(value));
                index += 2;
            }
            argument if argument.starts_with("--data-dir=") => {
                let value = argument.trim_start_matches("--data-dir=");
                if value.is_empty() {
                    return Err("--data-dir 缺少目录参数".to_owned());
                }
                data_dir = Some(std::path::PathBuf::from(value));
                index += 1;
            }
            "--mcp-stdio" => index += 1,
            other => return Err(format!("未知参数 {other}")),
        }
    }
    Ok(McpArgs::Run { data_dir })
}

fn main() {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    if arguments.iter().any(|argument| argument == "--mcp-stdio") {
        let parsed = match parse_mcp_args(&arguments) {
            Ok(parsed) => parsed,
            Err(error) => {
                eprintln!("OrbitDesk MCP stdio: {error}");
                std::process::exit(2);
            }
        };
        let data_dir = match parsed {
            McpArgs::Help => {
                println!(
                    "用法: orbit-desktop --mcp-stdio [--data-dir <工作区目录>]\n\
                     stdio 模式要求先在设置中启用 MCP 并配置访问级别与授权主机。"
                );
                return;
            }
            McpArgs::Run { data_dir } => data_dir,
        };
        if let Err(error) = orbit_ui::run_mcp_stdio(data_dir) {
            eprintln!("OrbitDesk MCP stdio: {error}");
            std::process::exit(1);
        }
        return;
    }
    orbit_ui::run();
}

#[cfg(test)]
mod tests {
    use super::{McpArgs, parse_mcp_args};
    use std::path::PathBuf;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_mcp_stdio_data_dir_forms() {
        assert_eq!(
            parse_mcp_args(&args(&["--mcp-stdio", "--data-dir", "/tmp/work"])),
            Ok(McpArgs::Run {
                data_dir: Some(PathBuf::from("/tmp/work"))
            })
        );
        assert_eq!(
            parse_mcp_args(&args(&["--mcp-stdio", "--data-dir=/tmp/work"])),
            Ok(McpArgs::Run {
                data_dir: Some(PathBuf::from("/tmp/work"))
            })
        );
        assert_eq!(
            parse_mcp_args(&args(&["--mcp-stdio"])),
            Ok(McpArgs::Run { data_dir: None })
        );
    }

    #[test]
    fn parses_mcp_help_and_rejects_invalid_arguments() {
        assert_eq!(
            parse_mcp_args(&args(&["--mcp-stdio", "--help"])),
            Ok(McpArgs::Help)
        );
        assert_eq!(
            parse_mcp_args(&args(&["--mcp-stdio", "-h"])),
            Ok(McpArgs::Help)
        );
        assert!(parse_mcp_args(&args(&["--mcp-stdio", "--data-dir"])).is_err());
        assert!(parse_mcp_args(&args(&["--mcp-stdio", "--data-dir="])).is_err());
        assert!(parse_mcp_args(&args(&["--mcp-stdio", "--bogus"])).is_err());
    }
}
