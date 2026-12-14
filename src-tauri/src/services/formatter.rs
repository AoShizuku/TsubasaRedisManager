use crate::error::{AppError, AppResult, ErrorCode};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::env;
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::Mutex;

const DEFAULT_TIMEOUT_MS: u64 = 5_000;
const MAX_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const DRAIN_GRACE_TIMEOUT_MS: u64 = 100;
const KILL_WAIT_GRACE_TIMEOUT_MS: u64 = 100;
const ABORT_JOIN_GRACE_TIMEOUT_MS: u64 = 10;
static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FormatterRunOptions {
    pub command: String,
    pub params: Option<String>,
    pub value_base64: String,
    pub key: Option<String>,
    pub field: Option<String>,
    pub score: Option<String>,
    pub member: Option<String>,
    pub timeout_ms: Option<u64>,
    pub max_output_bytes: Option<usize>,
    pub working_dir: Option<String>,
    pub allow_shell: Option<bool>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FormatterRunResult {
    pub stdout: String,
    pub stderr: String,
    pub status_code: Option<i32>,
    pub timed_out: bool,
    pub truncated: bool,
    pub preview_command: String,
}

#[derive(Debug)]
struct PreparedInvocation {
    command: String,
    args: Vec<String>,
    preview_command: String,
    hex_file: Option<NamedTempFile>,
}

#[derive(Debug)]
struct NamedTempFile {
    path: PathBuf,
    file: Option<File>,
}

impl NamedTempFile {
    fn new() -> io::Result<Self> {
        let temp_dir = std::env::temp_dir();
        let process_id = std::process::id();

        for _ in 0..100 {
            let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = temp_dir.join(format!(
                "rewrite-redis-formatter-{process_id}-{nanos}-{counter}.hex"
            ));

            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600);

            match options.open(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Some(file),
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }

        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not create unique formatter temporary file",
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Write for NamedTempFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file
            .as_mut()
            .expect("temporary file should be open")
            .write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file
            .as_mut()
            .expect("temporary file should be open")
            .flush()
    }
}

impl Drop for NamedTempFile {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = std::fs::remove_file(&self.path);
    }
}

pub async fn run_formatter(options: FormatterRunOptions) -> AppResult<FormatterRunResult> {
    let prepared = prepare_invocation(&options)?;
    let working_dir = resolve_working_dir(options.working_dir.as_deref())?;
    let timeout_ms = effective_timeout_ms(options.timeout_ms);
    let max_output_bytes = effective_max_output_bytes(options.max_output_bytes);
    let allow_shell = options.allow_shell.unwrap_or(false);

    execute_prepared(
        prepared,
        working_dir,
        Duration::from_millis(timeout_ms),
        max_output_bytes,
        allow_shell,
    )
    .await
}

fn effective_timeout_ms(value: Option<u64>) -> u64 {
    value.unwrap_or(DEFAULT_TIMEOUT_MS).clamp(1, MAX_TIMEOUT_MS)
}

fn effective_max_output_bytes(value: Option<usize>) -> usize {
    value
        .unwrap_or(DEFAULT_MAX_OUTPUT_BYTES)
        .clamp(1, MAX_OUTPUT_BYTES)
}

fn prepare_invocation(options: &FormatterRunOptions) -> AppResult<PreparedInvocation> {
    let command = options.command.trim().to_string();
    if command.is_empty() {
        return Err(formatter_error(ErrorCode::FormatterCommandMissing, None));
    }
    if options.allow_shell != Some(true)
        && command.split_whitespace().count() > 1
        && !Path::new(&command).is_file()
    {
        return Err(formatter_error(
            ErrorCode::FormatterCommandNotPath,
            Some(&command),
        ));
    }

    let value = base64::engine::general_purpose::STANDARD
        .decode(&options.value_base64)
        .map_err(|error| {
            formatter_error(ErrorCode::FormatterInvalidValue, Some(&error.to_string()))
        })?;
    let value_text = String::from_utf8_lossy(&value).to_string();
    let hex = encode_hex(&value);
    let params = options.params.as_deref().unwrap_or("");
    let mut hex_file = None;
    let hex_file_path = if params.contains("{HEX_FILE}") {
        let mut file = NamedTempFile::new().map_err(|error| {
            formatter_error(ErrorCode::FormatterIoFailed, Some(&error.to_string()))
        })?;
        file.write_all(hex.as_bytes()).map_err(|error| {
            formatter_error(ErrorCode::FormatterIoFailed, Some(&error.to_string()))
        })?;
        let path = file.path().to_string_lossy().to_string();
        hex_file = Some(file);
        path
    } else {
        String::new()
    };

    let replacements = [
        ("{VALUE}", value_text.as_str()),
        ("{HEX}", hex.as_str()),
        ("{HEX_FILE}", hex_file_path.as_str()),
        ("{KEY}", options.key.as_deref().unwrap_or("")),
        ("{FIELD}", options.field.as_deref().unwrap_or("")),
        ("{SCORE}", options.score.as_deref().unwrap_or("")),
        ("{MEMBER}", options.member.as_deref().unwrap_or("")),
    ];

    let arg_templates = shell_words::split(params).map_err(|error| {
        formatter_error(
            ErrorCode::FormatterTemplateInvalid,
            Some(&error.to_string()),
        )
    })?;
    let args = arg_templates
        .iter()
        .map(|arg| render_template(arg, &replacements))
        .collect::<Vec<_>>();
    let preview_command =
        shell_words::join(std::iter::once(command.as_str()).chain(args.iter().map(String::as_str)));

    Ok(PreparedInvocation {
        command,
        args,
        preview_command,
        hex_file,
    })
}

async fn execute_prepared(
    prepared: PreparedInvocation,
    working_dir: PathBuf,
    timeout: Duration,
    max_output_bytes: usize,
    allow_shell: bool,
) -> AppResult<FormatterRunResult> {
    let PreparedInvocation {
        command,
        args,
        preview_command,
        hex_file,
    } = prepared;
    let _hex_file = hex_file;
    let mut command = build_process_command(&command, &args, allow_shell)?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .current_dir(working_dir)
        .kill_on_drop(true);

    let mut child = command.spawn().map_err(|error| {
        formatter_error(ErrorCode::FormatterSpawnFailed, Some(&error.to_string()))
    })?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| formatter_error(ErrorCode::FormatterIoFailed, None))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| formatter_error(ErrorCode::FormatterIoFailed, None))?;
    let budget = Arc::new(Mutex::new(max_output_bytes));
    let stdout_output = Arc::new(Mutex::new(CapturedOutput::default()));
    let stderr_output = Arc::new(Mutex::new(CapturedOutput::default()));
    let stdout_task = tokio::spawn(read_limited(
        stdout,
        Arc::clone(&budget),
        Arc::clone(&stdout_output),
    ));
    let stderr_task = tokio::spawn(read_limited(stderr, budget, Arc::clone(&stderr_output)));

    let (mut status_code, mut timed_out) = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(result) => {
            let status = result.map_err(|error| {
                formatter_error(ErrorCode::FormatterIoFailed, Some(&error.to_string()))
            })?;
            (status.code(), false)
        }
        Err(_) => {
            // Timeout cleanup is deliberately bounded to the direct child process. Descendant
            // process tree cleanup needs platform-specific process groups/job objects.
            let _ = child.start_kill();
            let _ = tokio::time::timeout(
                Duration::from_millis(KILL_WAIT_GRACE_TIMEOUT_MS),
                child.wait(),
            )
            .await;
            (None, true)
        }
    };

    let drain_timeout = Duration::from_millis(DRAIN_GRACE_TIMEOUT_MS);
    let (stdout, stdout_aborted) =
        join_captured_output_with_timeout(stdout_task, stdout_output, drain_timeout).await?;
    let (stderr, stderr_aborted) =
        join_captured_output_with_timeout(stderr_task, stderr_output, drain_timeout).await?;
    if stdout_aborted || stderr_aborted {
        timed_out = true;
        status_code = None;
    }
    let truncated = stdout.truncated || stderr.truncated || stdout_aborted || stderr_aborted;

    Ok(FormatterRunResult {
        stdout: String::from_utf8_lossy(&stdout.bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr.bytes).into_owned(),
        status_code,
        timed_out,
        truncated,
        preview_command,
    })
}

// ── 可执行文件解析 ─────────────────────────────────────────────────────────
//
// 从 `build_process_command` 到 `executable_candidate_names` 这一组函数决定「启动哪个文件、拿什么路径启动」。
//
// - **启动用的路径补全成绝对路径，但不解析符号链接**（`launch_path`）。子进程的 argv[0] 就是这个路径，
//   unix 上有两类常见程序靠它认自己：venv 里的 `bin/python` 是指向系统解释器的符号链接，解释器按启动它的路径
//   往上找 `pyvenv.cfg` 认出 venv，拿解析后的路径启动就成了系统解释器，venv 里装的 `black` 之类全报
//   `No module named`；busybox、用符号链接装的 rustup 代理（`cargo -> rustup`）按 argv[0] 分派，解析后都成了
//   同一个程序。相对路径仍要补全：设了 `current_dir` 之后，`Command` 按哪个目录解析相对的程序路径是平台相关的。
//   解析到底的路径（`canonical_file`）只拿来检查：文件存在，以及 Windows 上链接的目标也不是批处理
//   （只看名字的话，指向 `.bat` 的符号链接能绕过拒绝）。
// - **图形应用的 `PATH` 不是终端里的 `PATH`。** macOS 上从程序坞、访达启动的应用继承的是 launchd 的最小 `PATH`
//   （`/usr/bin:/bin:/usr/sbin:/sbin`）；Linux 视桌面环境而定，`~/.local/bin`、`~/.cargo/bin` 经常不在图形会话的
//   `PATH` 里。终端里能跑的命令在应用里可能找不到，所以 `formatter.executable_not_found` 带上平台
//   （`HOST_PLATFORM`），非 Windows 的句子说明这一点、建议改填绝对路径（给了路径就不查 `PATH`）。
// - **macOS 在 `PATH` 末尾追加 Homebrew 的目录**（`EXTRA_SEARCH_DIRS`）。放末尾是为了不改变 `PATH` 里已有同名命令的
//   优先级：只补上原本找不到的，不顶替 `PATH` 里已有的选择。
// - **unix 上查 `PATH` 看执行位**（`has_execute_permission`）。shell 查 `PATH` 时跳过没有执行权限的同名文件、接着往后找；
//   不看的话，`PATH` 靠前的目录里一个不可执行的同名文件就会被选中，启动时报 `formatter.spawn_failed`，而同一个命令
//   在终端里能跑。用户直接给的路径不看执行位：启动失败时系统的原文（Permission denied）比「找不到」更说明问题。
// - **不在启动时跑登录 shell 读 `PATH`**（`$SHELL -l -c 'echo $PATH'`）。它会执行用户的 rc 文件：慢的 rc 拖慢启动，
//   有副作用的 rc 每次启动都执行一遍。

fn build_process_command(command: &str, args: &[String], allow_shell: bool) -> AppResult<Command> {
    if allow_shell && args.is_empty() {
        return raw_shell_command(command);
    }

    let executable = resolve_executable(command)?;
    let mut process = Command::new(executable);
    process.args(args);
    Ok(process)
}

#[cfg(windows)]
fn raw_shell_command(command_line: &str) -> AppResult<Command> {
    let mut command = Command::new(resolve_system_shell()?);
    command.raw_arg(format!("/C {command_line}"));
    Ok(command)
}

#[cfg(not(windows))]
fn raw_shell_command(command_line: &str) -> AppResult<Command> {
    let mut command = Command::new(resolve_system_shell()?);
    command.arg("-c").arg(command_line);
    Ok(command)
}

#[cfg(windows)]
fn resolve_system_shell() -> AppResult<PathBuf> {
    if let Some(system_directory) = windows_system_directory() {
        // 系统目录本来就是绝对路径；同 `resolve_executable`，只检查、不拿解析后的路径启动
        let candidate = system_directory.join("cmd.exe");
        if canonical_file(&candidate).is_some() {
            return Ok(candidate);
        }
    }

    Err(formatter_error(
        ErrorCode::FormatterShellNotFound,
        Some("cmd.exe"),
    ))
}

#[cfg(windows)]
fn windows_system_directory() -> Option<PathBuf> {
    let mut buffer = vec![0u16; 260];

    loop {
        let length = unsafe {
            windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
                buffer.as_mut_ptr(),
                buffer.len() as u32,
            )
        };
        if length == 0 {
            return None;
        }

        let length = length as usize;
        if length < buffer.len() {
            return Some(PathBuf::from(String::from_utf16_lossy(&buffer[..length])));
        }

        buffer.resize(length + 1, 0);
    }
}

/// 启动 `/bin/sh` 本身，不启动它指向的文件：有的发行版上它是指向 bash 的符号链接，
/// bash 按 argv[0] 是不是 `sh` 决定进不进 POSIX 模式。
#[cfg(not(windows))]
fn resolve_system_shell() -> AppResult<PathBuf> {
    let shell = Path::new("/bin/sh");
    canonical_file(shell)
        .map(|_| shell.to_path_buf())
        .ok_or_else(|| formatter_error(ErrorCode::FormatterShellNotFound, Some("/bin/sh")))
}

/// 结构化模式下要启动的文件。用户给了路径（绝对路径，或带分隔符的相对路径）就用它，裸命令名按 `PATH` 找。
/// 返回启动用的路径（`launch_path`），不是解析到底的路径。
fn resolve_executable(command: &str) -> AppResult<PathBuf> {
    let path = Path::new(command);
    if is_rejected_structured_executable(path) {
        return Err(rejected_batch_file_error(command));
    }
    if path.is_absolute() || contains_path_separator(command) {
        let target = canonical_file(path).ok_or_else(|| executable_not_found(command, "file"))?;
        if is_rejected_structured_executable(&target) {
            return Err(rejected_batch_file_error(command));
        }
        return launch_path(path).map_err(|error| {
            formatter_error(ErrorCode::FormatterIoFailed, Some(&error.to_string()))
        });
    }

    let directories = executable_search_dirs(env::var_os("PATH").as_deref(), EXTRA_SEARCH_DIRS);
    find_executable_in(command, &directories).ok_or_else(|| executable_not_found(command, "path"))
}

/// `formatter.executable_not_found`。args：`lookup`（`file`：给的路径不是文件；`path`：`PATH` 里没有）、
/// `platform`（`HOST_PLATFORM`）。detail 是用户填的命令。
fn executable_not_found(command: &str, lookup: &'static str) -> AppError {
    AppError::coded(ErrorCode::FormatterExecutableNotFound)
        .arg("lookup", lookup)
        .arg("platform", HOST_PLATFORM)
        .detail(command)
        .into()
}

/// `formatter.executable_not_found` 的 `platform`，前端按它出句子。平台由后端判，前端不另做判定。
/// Linux 以外的 unix 用 Linux 那一句：`PATH` 同样由图形会话决定。
#[cfg(windows)]
const HOST_PLATFORM: &str = "windows";
#[cfg(target_os = "macos")]
const HOST_PLATFORM: &str = "macos";
#[cfg(not(any(windows, target_os = "macos")))]
const HOST_PLATFORM: &str = "linux";

fn rejected_batch_file_error(command: &str) -> AppError {
    formatter_error(ErrorCode::FormatterBatchNeedsShell, Some(command))
}

fn contains_path_separator(command: &str) -> bool {
    command.contains('/') || command.contains('\\')
}

/// 存在性检查：是文件（跟随符号链接），而且能解析到底。返回解析到底的路径，只拿来检查，不拿来启动。
fn canonical_file<P>(path: P) -> Option<PathBuf>
where
    P: AsRef<Path>,
{
    let path = path.as_ref();
    if !path.is_file() {
        return None;
    }
    path.canonicalize().ok()
}

/// 启动用的路径：补全成绝对路径，不解析符号链接。
fn launch_path(path: &Path) -> io::Result<PathBuf> {
    std::path::absolute(path)
}

/// 结构化模式不启动 Windows 批处理：`.bat` / `.cmd` 的参数转义规则容易被构造成命令注入。
/// 用户给的名字与链接解析到底的目标都要判。
#[cfg(windows)]
fn is_rejected_structured_executable(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd")
        })
}

#[cfg(not(windows))]
fn is_rejected_structured_executable(_path: &Path) -> bool {
    false
}

/// macOS 追加在 `PATH` 末尾的目录：Apple 芯片与 Intel 上 Homebrew 的 `bin`。
#[cfg(target_os = "macos")]
const EXTRA_SEARCH_DIRS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin"];
#[cfg(not(target_os = "macos"))]
const EXTRA_SEARCH_DIRS: &[&str] = &[];

/// 按顺序要查的目录：`PATH` 的各项，再接上 `extra` 里 `PATH` 没有的。接在末尾，不改变已有同名命令的优先级。
fn executable_search_dirs(path_var: Option<&OsStr>, extra: &[&str]) -> Vec<PathBuf> {
    let mut directories: Vec<PathBuf> = path_var
        .map(|value| env::split_paths(value).collect())
        .unwrap_or_default();
    for directory in extra {
        let directory = PathBuf::from(directory);
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    }
    directories
}

/// 在 `directories` 里按顺序找裸命令名。空项、`.` 与相对目录跳过：结构化模式不从工作目录找程序。
fn find_executable_in(command: &str, directories: &[PathBuf]) -> Option<PathBuf> {
    for directory in directories {
        if directory.as_os_str().is_empty()
            || directory.as_path() == Path::new(".")
            || directory.is_relative()
        {
            continue;
        }

        for candidate_name in executable_candidate_names(command) {
            if let Some(path) = path_candidate(&directory.join(candidate_name)) {
                return Some(path);
            }
        }
    }

    None
}

/// `PATH` 里的一个候选：名字与链接目标都不是批处理、是文件、有执行位。不合格就跳过，接着往后找。
fn path_candidate(candidate: &Path) -> Option<PathBuf> {
    if is_rejected_structured_executable(candidate) {
        return None;
    }
    let target = canonical_file(candidate)?;
    if is_rejected_structured_executable(&target) || !has_execute_permission(&target) {
        return None;
    }
    launch_path(candidate).ok()
}

/// 有没有执行位，同 shell 查 `PATH` 时的跳过规则。只看权限位里有没有 `x`，不按当前用户判（不是 `access(X_OK)`）。
#[cfg(unix)]
fn has_execute_permission(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    std::fs::metadata(path).is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
}

/// Windows 没有执行位：能不能执行看扩展名，候选名已按 `PATHEXT` 筛过。
#[cfg(not(unix))]
fn has_execute_permission(_path: &Path) -> bool {
    true
}

#[cfg(windows)]
fn executable_candidate_names(command: &str) -> Vec<String> {
    if Path::new(command).extension().is_some() {
        if is_rejected_structured_executable(Path::new(command)) {
            return Vec::new();
        }
        return vec![command.to_string()];
    }

    safe_pathext_extensions()
        .into_iter()
        .map(|extension| format!("{command}{extension}"))
        .collect()
}

#[cfg(windows)]
fn safe_pathext_extensions() -> Vec<String> {
    let mut extensions = vec![".EXE".to_string(), ".COM".to_string()];
    if let Ok(pathext) = env::var("PATHEXT") {
        for extension in pathext.split(';') {
            let extension = extension.trim();
            if extension.is_empty()
                || extension.eq_ignore_ascii_case(".bat")
                || extension.eq_ignore_ascii_case("bat")
                || extension.eq_ignore_ascii_case(".cmd")
                || extension.eq_ignore_ascii_case("cmd")
            {
                continue;
            }

            let extension = if extension.starts_with('.') {
                extension.to_string()
            } else {
                format!(".{extension}")
            };
            if !extensions
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&extension))
            {
                extensions.push(extension);
            }
        }
    }
    extensions
}

#[cfg(not(windows))]
fn executable_candidate_names(command: &str) -> Vec<String> {
    vec![command.to_string()]
}

fn resolve_working_dir(working_dir: Option<&str>) -> AppResult<PathBuf> {
    let Some(working_dir) = working_dir else {
        return Ok(std::env::temp_dir());
    };
    let working_dir = working_dir.trim();
    if working_dir.is_empty() {
        return Ok(std::env::temp_dir());
    }

    let resolved = Path::new(working_dir).canonicalize().map_err(|error| {
        formatter_error(
            ErrorCode::FormatterWorkingDirInvalid,
            Some(&error.to_string()),
        )
    })?;
    if !resolved.is_dir() {
        return Err(formatter_error(
            ErrorCode::FormatterWorkingDirInvalid,
            Some(working_dir),
        ));
    }

    Ok(resolved)
}

#[derive(Debug, Clone, Default)]
struct CapturedOutput {
    bytes: Vec<u8>,
    truncated: bool,
}

async fn read_limited<R>(
    mut reader: R,
    budget: Arc<Mutex<usize>>,
    output: Arc<Mutex<CapturedOutput>>,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
{
    let mut buffer = [0u8; 8 * 1024];

    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }

        let mut remaining = budget.lock().await;
        let keep = read.min(*remaining);
        let mut output = output.lock().await;
        if keep > 0 {
            output.bytes.extend_from_slice(&buffer[..keep]);
            *remaining -= keep;
        }
        if keep < read {
            output.truncated = true;
        }
    }

    Ok(())
}

async fn join_captured_output_with_timeout(
    mut task: tokio::task::JoinHandle<io::Result<()>>,
    output: Arc<Mutex<CapturedOutput>>,
    timeout: Duration,
) -> AppResult<(CapturedOutput, bool)> {
    match tokio::time::timeout(timeout, &mut task).await {
        Ok(result) => {
            map_captured_output_join(result)?;
            Ok((output.lock().await.clone(), false))
        }
        Err(_) => {
            task.abort();
            let _ = tokio::time::timeout(
                Duration::from_millis(ABORT_JOIN_GRACE_TIMEOUT_MS),
                &mut task,
            )
            .await;
            let mut output = output.lock().await;
            output.truncated = true;
            Ok((output.clone(), true))
        }
    }
}

fn map_captured_output_join(
    result: Result<io::Result<()>, tokio::task::JoinError>,
) -> AppResult<()> {
    result
        .map_err(|error| formatter_error(ErrorCode::FormatterIoFailed, Some(&error.to_string())))?
        .map_err(|error| formatter_error(ErrorCode::FormatterIoFailed, Some(&error.to_string())))
}

fn render_template(input: &str, replacements: &[(&str, &str)]) -> String {
    let mut rendered = String::with_capacity(input.len());
    let mut remaining = input;

    while !remaining.is_empty() {
        if let Some((token, value)) = replacements
            .iter()
            .find(|(token, _)| remaining.starts_with(token))
        {
            rendered.push_str(value);
            remaining = &remaining[token.len()..];
        } else {
            let ch = remaining
                .chars()
                .next()
                .expect("remaining input should not be empty");
            rendered.push(ch);
            remaining = &remaining[ch.len_utf8()..];
        }
    }

    rendered
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// 格式化器的失败（`formatter.*`）。detail 是系统调用的原文或出问题的命令、路径，不翻译。
pub fn formatter_error(code: ErrorCode, detail: Option<&str>) -> AppError {
    let error = AppError::coded(code);
    match detail {
        Some(detail) => error.detail(detail).into(),
        None => error.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorArg;
    use base64::Engine;
    #[cfg(windows)]
    use serial_test::serial;

    #[cfg(windows)]
    struct EnvVarGuard {
        key: &'static str,
        original: Option<std::ffi::OsString>,
    }

    #[cfg(windows)]
    impl EnvVarGuard {
        fn set<P>(key: &'static str, value: P) -> Self
        where
            P: AsRef<std::ffi::OsStr>,
        {
            let original = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, original }
        }
    }

    #[cfg(windows)]
    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            match &self.original {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }

    fn options(params: &str) -> FormatterRunOptions {
        FormatterRunOptions {
            command: "formatter-bin".into(),
            params: Some(params.into()),
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"hello world"),
            key: Some("redis:key".into()),
            field: Some("hash-field".into()),
            score: Some("42".into()),
            member: Some("zmember".into()),
            timeout_ms: None,
            max_output_bytes: None,
            working_dir: None,
            allow_shell: None,
        }
    }

    #[test]
    fn clamps_formatter_timeout_to_default_minimum_and_hard_cap() {
        assert_eq!(effective_timeout_ms(None), DEFAULT_TIMEOUT_MS);
        assert_eq!(effective_timeout_ms(Some(0)), 1);
        assert_eq!(effective_timeout_ms(Some(u64::MAX)), MAX_TIMEOUT_MS);
    }

    #[test]
    fn clamps_formatter_output_limit_to_default_minimum_and_hard_cap() {
        assert_eq!(effective_max_output_bytes(None), DEFAULT_MAX_OUTPUT_BYTES);
        assert_eq!(effective_max_output_bytes(Some(0)), 1);
        assert_eq!(
            effective_max_output_bytes(Some(usize::MAX)),
            MAX_OUTPUT_BYTES
        );
    }

    #[test]
    fn renders_supported_templates_in_params() {
        let prepared = prepare_invocation(&options(
            "--key {KEY} --field {FIELD} --score {SCORE} --member {MEMBER} --value \"{VALUE}\" --hex {HEX}",
        ))
        .expect("templates should render");

        assert_eq!(prepared.command, "formatter-bin");
        assert_eq!(
            prepared.args,
            vec![
                "--key",
                "redis:key",
                "--field",
                "hash-field",
                "--score",
                "42",
                "--member",
                "zmember",
                "--value",
                "hello world",
                "--hex",
                "68656c6c6f20776f726c64",
            ]
        );
        assert!(prepared.hex_file.is_none());
    }

    #[test]
    fn creates_hex_file_for_hex_file_template_and_removes_it_on_drop() {
        let path = {
            let prepared = prepare_invocation(&options("--hex-file \"{HEX_FILE}\""))
                .expect("hex file template should render");
            let path = prepared
                .hex_file
                .as_ref()
                .expect("hex file should be created")
                .path()
                .to_path_buf();

            assert!(path.exists());
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "68656c6c6f20776f726c64"
            );
            assert_eq!(
                prepared.args,
                vec!["--hex-file".to_string(), path.to_string_lossy().to_string()]
            );
            path
        };

        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn creates_hex_file_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let prepared = prepare_invocation(&options("--hex-file \"{HEX_FILE}\""))
            .expect("hex file template should render");
        let path = prepared
            .hex_file
            .as_ref()
            .expect("hex file should be created")
            .path();
        let mode = std::fs::metadata(path)
            .expect("hex file metadata should be readable")
            .permissions()
            .mode();

        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn rejects_invalid_base64_content() {
        let mut bad = options("{VALUE}");
        bad.value_base64 = "not base64@@".into();

        let err = prepare_invocation(&bad).expect_err("invalid base64 should fail");

        assert!(matches!(
            err,
            ref error if error.code() == ErrorCode::FormatterInvalidValue
        ));
    }

    #[test]
    fn preserves_literal_tokens_inside_replacement_values() {
        let mut literal = options("--value {VALUE}");
        literal.value_base64 = base64::engine::general_purpose::STANDARD.encode(b"{HEX}");

        let prepared = prepare_invocation(&literal).expect("literal token text should render");

        assert_eq!(prepared.args, vec!["--value", "{HEX}"]);
    }

    #[test]
    fn replacement_values_cannot_add_or_requote_arguments() {
        let mut literal = options("--value \"{VALUE}\"");
        literal.value_base64 = base64::engine::general_purpose::STANDARD.encode(b"x\" --flag \"y");

        let prepared = prepare_invocation(&literal).expect("literal value should render");

        assert_eq!(prepared.args, vec!["--value", "x\" --flag \"y"]);
    }

    #[test]
    fn replacement_values_with_spaces_stay_in_one_argument() {
        let mut literal = options("--value {VALUE}");
        literal.value_base64 =
            base64::engine::general_purpose::STANDARD.encode(b"hello --flag world");

        let prepared = prepare_invocation(&literal).expect("literal value should render");

        assert_eq!(prepared.args, vec!["--value", "hello --flag world"]);
    }

    #[test]
    fn preview_command_quotes_arguments_with_shell_syntax() {
        let mut literal = options("--value {VALUE}");
        literal.value_base64 =
            base64::engine::general_purpose::STANDARD.encode(b"hello --flag world");

        let prepared = prepare_invocation(&literal).expect("literal value should render");
        let preview_args = shell_words::join(prepared.args.iter().map(String::as_str));

        assert_eq!(
            prepared.preview_command,
            format!("formatter-bin {preview_args}")
        );
    }

    #[test]
    fn preview_command_quotes_spaced_command_path() {
        let (dir, command) = copy_rust_exe_to_spaced_path();
        let mut literal = options("--version");
        literal.command = command.to_string_lossy().to_string();

        let prepared = prepare_invocation(&literal).expect("spaced command should prepare");
        let preview_parts =
            shell_words::split(&prepared.preview_command).expect("preview should parse");
        let _ = std::fs::remove_dir_all(dir);

        assert_eq!(preview_parts, vec![prepared.command, "--version".into()]);
    }

    #[test]
    fn rejects_unparseable_params_template_before_rendering() {
        let bad = options("--key \"{KEY}");

        let err = prepare_invocation(&bad).expect_err("unbalanced quote should fail");

        assert!(matches!(
            err,
            ref error if error.code() == ErrorCode::FormatterTemplateInvalid
        ));
    }

    fn rust_exe() -> String {
        std::env::var("CARGO").unwrap_or_else(|_| "cargo".into())
    }

    /// 这个测试自己的临时目录（已建好）。
    fn scratch_dir(label: &str) -> PathBuf {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rewrite-redis-{label}-{}-{counter}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("scratch dir should be created");
        dir
    }

    #[cfg(unix)]
    fn try_symlink_file(target: &Path, link: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).expect("symlink should be created");
        true
    }

    /// Windows 上建符号链接要管理员权限或开发者模式，建不了就跳过这个测试（返回 false）。
    #[cfg(windows)]
    fn try_symlink_file(target: &Path, link: &Path) -> bool {
        match std::os::windows::fs::symlink_file(target, link) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("skipped: cannot create a symlink here ({error})");
                false
            }
        }
    }

    fn copy_rust_exe_to_spaced_path() -> (PathBuf, PathBuf) {
        let source = PathBuf::from(rust_exe())
            .canonicalize()
            .expect("cargo executable path should resolve");
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rewrite redis formatter spaced {} {counter}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("spaced temp dir should be created");
        let file_name = source
            .file_name()
            .expect("cargo executable should have a file name");
        let destination = dir.join(file_name);
        std::fs::copy(&source, &destination).expect("cargo executable should be copied");
        let permissions = std::fs::metadata(&source)
            .expect("source metadata should be readable")
            .permissions();
        std::fs::set_permissions(&destination, permissions)
            .expect("destination permissions should be set");

        (dir, destination)
    }

    #[cfg(windows)]
    fn stdout_stderr_command() -> String {
        "echo formatter stdout && echo formatter stderr 1>&2".into()
    }

    #[cfg(not(windows))]
    fn stdout_stderr_command() -> String {
        "printf 'formatter stdout\\n'; printf 'formatter stderr\\n' >&2".into()
    }

    #[cfg(windows)]
    fn large_stdout_stderr_command() -> String {
        "echo 1234567890 && echo abcdefghij 1>&2".into()
    }

    #[cfg(not(windows))]
    fn large_stdout_stderr_command() -> String {
        "printf '1234567890\\n'; printf 'abcdefghij\\n' >&2".into()
    }

    #[cfg(windows)]
    fn print_working_dir_command() -> String {
        "cd".into()
    }

    #[cfg(not(windows))]
    fn print_working_dir_command() -> String {
        "pwd".into()
    }

    #[cfg(windows)]
    fn sleep_command() -> String {
        "ping -n 3 127.0.0.1 >nul".into()
    }

    #[cfg(not(windows))]
    fn sleep_command() -> String {
        "sleep 2".into()
    }

    #[cfg(windows)]
    fn exits_with_background_pipe_holder_command() -> String {
        "start /B \"\" ping -n 6 127.0.0.1".into()
    }

    #[cfg(not(windows))]
    fn exits_with_background_pipe_holder_command() -> String {
        "sleep 5 &".into()
    }

    #[cfg(windows)]
    fn marker_then_pipe_holder_command() -> String {
        "echo formatter-marker && start /B \"\" ping -n 6 127.0.0.1".into()
    }

    #[cfg(not(windows))]
    fn marker_then_pipe_holder_command() -> String {
        "printf 'formatter-marker\\n'; sleep 5 &".into()
    }

    #[tokio::test]
    async fn runs_formatter_command_and_captures_stdout_stderr_and_status() {
        let result = run_formatter(FormatterRunOptions {
            command: stdout_stderr_command(),
            params: None,
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: None,
            allow_shell: Some(true),
        })
        .await
        .expect("shell command should run");

        assert!(result.stdout.contains("formatter stdout"));
        assert!(result.stderr.contains("formatter stderr"));
        assert_eq!(result.status_code, Some(0));
        assert!(!result.timed_out);
        assert!(!result.truncated);
    }

    #[tokio::test]
    async fn allows_existing_command_path_with_spaces_when_shell_is_disabled() {
        let (dir, command) = copy_rust_exe_to_spaced_path();
        let result = run_formatter(FormatterRunOptions {
            command: command.to_string_lossy().to_string(),
            params: Some("--version".into()),
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: None,
            allow_shell: None,
        })
        .await;
        let _ = std::fs::remove_dir_all(dir);
        let result = result.expect("spaced executable path should run without shell");

        assert!(result.stdout.contains("cargo"));
        assert_eq!(result.status_code, Some(0));
    }

    #[tokio::test]
    async fn runs_existing_command_path_with_spaces_in_structured_shell_mode() {
        let (dir, command) = copy_rust_exe_to_spaced_path();
        let result = run_formatter(FormatterRunOptions {
            command: command.to_string_lossy().to_string(),
            params: Some("--version".into()),
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: None,
            allow_shell: Some(true),
        })
        .await;
        let _ = std::fs::remove_dir_all(dir);
        let result = result.expect("spaced executable path should run in shell mode");

        assert!(
            result.stdout.contains("cargo"),
            "stdout={:?} stderr={:?} status={:?}",
            result.stdout,
            result.stderr,
            result.status_code
        );
        assert_eq!(result.status_code, Some(0));
    }

    #[tokio::test]
    async fn structured_shell_mode_does_not_invoke_shell_for_arguments() {
        let result = run_formatter(FormatterRunOptions {
            command: rust_exe(),
            params: Some("--version \"x\\\" & echo injected & \\\"\"".into()),
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: None,
            allow_shell: Some(true),
        })
        .await
        .expect("structured allow_shell invocation should run directly");

        let combined_output = format!("{}{}", result.stdout, result.stderr);
        assert!(!combined_output.contains("injected"));
        assert!(result.stdout.contains("cargo"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn raw_shell_uses_system_cmd_not_working_dir_cmd() {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let working_dir = std::env::temp_dir().join(format!(
            "rewrite-redis-fake-cmd-{}-{counter}",
            std::process::id()
        ));
        std::fs::create_dir_all(&working_dir).expect("fake cmd dir should be created");
        std::fs::copy(
            std::env::current_exe().expect("test executable should resolve"),
            working_dir.join("cmd.exe"),
        )
        .expect("fake cmd should be copied");

        let result = run_formatter(FormatterRunOptions {
            command: "echo shell-ok".into(),
            params: None,
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: Some(working_dir.to_string_lossy().to_string()),
            allow_shell: Some(true),
        })
        .await;
        let _ = std::fs::remove_dir_all(working_dir);
        let result = result.expect("raw shell should use the system cmd");

        assert!(
            result.stdout.contains("shell-ok"),
            "stdout={:?} stderr={:?} status={:?}",
            result.stdout,
            result.stderr,
            result.status_code
        );
    }

    #[cfg(windows)]
    #[test]
    #[serial]
    fn system_shell_ignores_arbitrary_comspec() {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rewrite-redis-fake-comspec-{}-{counter}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("fake comspec dir should be created");
        let fake_cmd = dir.join("cmd.exe");
        std::fs::copy(
            std::env::current_exe().expect("test executable should resolve"),
            &fake_cmd,
        )
        .expect("fake comspec should be copied");
        let _comspec_guard = EnvVarGuard::set("COMSPEC", &fake_cmd);

        let resolved = resolve_system_shell().expect("system shell should resolve");
        let fake_cmd = fake_cmd
            .canonicalize()
            .expect("fake cmd should canonicalize");

        let _ = std::fs::remove_dir_all(dir);
        assert_ne!(resolved, fake_cmd);
        assert_eq!(
            resolved.file_name().and_then(|name| name.to_str()),
            Some("cmd.exe")
        );
    }

    #[cfg(windows)]
    #[test]
    #[serial]
    fn system_shell_ignores_arbitrary_systemroot() {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rewrite-redis-fake-systemroot-{}-{counter}",
            std::process::id()
        ));
        let fake_system32 = dir.join("System32");
        std::fs::create_dir_all(&fake_system32).expect("fake System32 should be created");
        let fake_cmd = fake_system32.join("cmd.exe");
        std::fs::copy(
            std::env::current_exe().expect("test executable should resolve"),
            &fake_cmd,
        )
        .expect("fake system cmd should be copied");
        let _systemroot_guard = EnvVarGuard::set("SystemRoot", &dir);

        let resolved = resolve_system_shell().expect("system shell should resolve");
        let fake_cmd = fake_cmd
            .canonicalize()
            .expect("fake cmd should canonicalize");

        let _ = std::fs::remove_dir_all(dir);
        assert_ne!(resolved, fake_cmd);
        assert_eq!(
            resolved.file_name().and_then(|name| name.to_str()),
            Some("cmd.exe")
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    #[serial]
    async fn structured_bare_command_ignores_working_dir_fake_executable() {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let working_dir = std::env::temp_dir().join(format!(
            "rewrite-redis-fake-cargo-{}-{counter}",
            std::process::id()
        ));
        std::fs::create_dir_all(&working_dir).expect("fake cargo dir should be created");
        std::fs::copy(
            std::env::current_exe().expect("test executable should resolve"),
            working_dir.join("cargo.exe"),
        )
        .expect("fake cargo should be copied");

        let result = run_formatter(FormatterRunOptions {
            command: "cargo".into(),
            params: Some("--version".into()),
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: Some(working_dir.to_string_lossy().to_string()),
            allow_shell: None,
        })
        .await;
        let _ = std::fs::remove_dir_all(working_dir);
        let result = result.expect("bare executable should resolve from PATH");

        assert!(
            result.stdout.contains("cargo"),
            "stdout={:?} stderr={:?} status={:?}",
            result.stdout,
            result.stderr,
            result.status_code
        );
        assert_eq!(result.status_code, Some(0));
    }

    #[cfg(windows)]
    #[test]
    #[serial]
    fn structured_path_resolution_ignores_cmd_batch_candidates() {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rewrite-redis-path-cmd-only-{}-{counter}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("cmd-only path dir should be created");
        std::fs::write(dir.join("formatter.cmd"), "@echo should-not-run\r\n")
            .expect("formatter cmd should be written");
        let _path_guard = EnvVarGuard::set("PATH", &dir);

        let result = resolve_executable("formatter");

        let _ = std::fs::remove_dir_all(dir);
        let err = result.expect_err("cmd should not resolve");
        assert!(matches!(
            err,
            ref error if error.code() == ErrorCode::FormatterExecutableNotFound
        ));
    }

    #[cfg(windows)]
    #[test]
    #[serial]
    fn structured_path_resolution_includes_exe_when_pathext_omits_it() {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rewrite-redis-path-exe-only-{}-{counter}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("exe-only path dir should be created");
        let executable = dir.join("formatter.exe");
        std::fs::copy(
            std::env::current_exe().expect("test executable should resolve"),
            &executable,
        )
        .expect("formatter exe should be copied");
        let _path_guard = EnvVarGuard::set("PATH", &dir);
        let _pathext_guard = EnvVarGuard::set("PATHEXT", ".BAT;.CMD");

        let resolved = resolve_executable("formatter").expect("exe should resolve");

        // 候选名的扩展名取自列表（`.EXE`），大小写可能与磁盘上的不同，按解析到底的路径比
        // 不是解析到底的 `\\?\` 路径，是 PATH 里那一项接上候选名
        let same_file = resolved.canonicalize().ok() == executable.canonicalize().ok();
        let unresolved = resolved.starts_with(&dir);
        let _ = std::fs::remove_dir_all(dir);
        assert!(same_file, "resolved={resolved:?}");
        assert!(unresolved, "resolved={resolved:?}");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn structured_mode_rejects_explicit_cmd_batch_path() {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rewrite-redis-explicit-cmd-{}-{counter}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("explicit cmd dir should be created");
        let command = dir.join("formatter.cmd");
        std::fs::write(&command, "@echo should-not-run\r\n")
            .expect("formatter cmd should be written");

        let err = run_formatter(FormatterRunOptions {
            command: command.to_string_lossy().to_string(),
            params: Some("--version".into()),
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: None,
            allow_shell: None,
        })
        .await
        .expect_err("structured mode should reject cmd batch files");
        let _ = std::fs::remove_dir_all(dir);

        assert!(matches!(
            err,
            ref error if error.code() == ErrorCode::FormatterBatchNeedsShell
        ));
    }

    #[tokio::test]
    async fn rejects_missing_bare_executable_before_spawn() {
        let err = run_formatter(FormatterRunOptions {
            command: "rewrite-redis-definitely-missing-formatter-executable".into(),
            params: None,
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: None,
            allow_shell: None,
        })
        .await
        .expect_err("missing executable should be rejected before spawn");

        assert!(matches!(
            err,
            ref error if error.code() == ErrorCode::FormatterExecutableNotFound
        ));
        let payload = err.payload();
        assert_eq!(payload.args.get("lookup"), Some(&ErrorArg::from("path")));
        assert_eq!(
            payload.args.get("platform"),
            Some(&ErrorArg::from(HOST_PLATFORM))
        );
        assert_eq!(
            payload.detail.as_deref(),
            Some("rewrite-redis-definitely-missing-formatter-executable")
        );
    }

    #[test]
    fn missing_explicit_path_reports_file_lookup() {
        let dir = scratch_dir("missing-explicit");
        let missing = dir.join("formatter-missing");

        let err = resolve_executable(&missing.to_string_lossy())
            .expect_err("missing explicit path should not resolve");
        let _ = std::fs::remove_dir_all(dir);

        assert_eq!(err.code(), ErrorCode::FormatterExecutableNotFound);
        let payload = err.payload();
        assert_eq!(payload.args.get("lookup"), Some(&ErrorArg::from("file")));
        assert_eq!(
            payload.args.get("platform"),
            Some(&ErrorArg::from(HOST_PLATFORM))
        );
    }

    #[test]
    fn extra_search_dirs_go_after_path_without_duplicates() {
        let path_var =
            std::env::join_paths(["/first/bin", "/usr/local/bin"]).expect("PATH should join");

        let directories =
            executable_search_dirs(Some(&path_var), &["/opt/homebrew/bin", "/usr/local/bin"]);

        assert_eq!(
            directories,
            vec![
                PathBuf::from("/first/bin"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/opt/homebrew/bin"),
            ]
        );
        assert_eq!(
            executable_search_dirs(None, &["/opt/homebrew/bin"]),
            vec![PathBuf::from("/opt/homebrew/bin")]
        );
    }

    #[test]
    fn explicit_path_is_launched_unresolved() {
        let dir = scratch_dir("explicit-unresolved");
        let file = dir.join("formatter-plain");
        std::fs::write(&file, "plain").expect("formatter file should be written");

        let resolved = resolve_executable(&file.to_string_lossy());
        let _ = std::fs::remove_dir_all(dir);
        let resolved = resolved.expect("existing explicit path should resolve");

        // macOS 的临时目录在 `/var` 下（指向 `/private/var`），Windows 上解析到底是 `\\?\` 路径：都不该出现
        assert_eq!(resolved, file);
    }

    #[test]
    fn explicit_symlink_is_launched_as_the_link() {
        let dir = scratch_dir("explicit-symlink");
        let target = dir.join("formatter-target");
        let link = dir.join("formatter-link");
        std::fs::write(&target, "target").expect("formatter target should be written");
        if !try_symlink_file(&target, &link) {
            let _ = std::fs::remove_dir_all(dir);
            return;
        }

        let resolved = resolve_executable(&link.to_string_lossy());
        let _ = std::fs::remove_dir_all(dir);

        assert_eq!(resolved.expect("symlink should resolve"), link);
    }

    #[cfg(windows)]
    #[test]
    fn structured_mode_rejects_symlink_to_batch_file() {
        let dir = scratch_dir("symlink-to-batch");
        let batch = dir.join("formatter.cmd");
        let link = dir.join("formatter.exe");
        std::fs::write(&batch, "@echo should-not-run\r\n")
            .expect("formatter cmd should be written");
        if !try_symlink_file(&batch, &link) {
            let _ = std::fs::remove_dir_all(dir);
            return;
        }

        let explicit = resolve_executable(&link.to_string_lossy());
        let in_path = find_executable_in("formatter.exe", std::slice::from_ref(&dir));
        let _ = std::fs::remove_dir_all(dir);

        let err = explicit.expect_err("symlink to a batch file should be rejected");
        assert_eq!(err.code(), ErrorCode::FormatterBatchNeedsShell);
        assert_eq!(
            in_path, None,
            "PATH lookup should skip a symlink to a batch file"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_script_sees_the_link_as_dollar_zero() {
        use std::os::unix::fs::PermissionsExt;

        let dir = scratch_dir("dollar-zero");
        let script = dir.join("formatter-target.sh");
        let link = dir.join("formatter-link");
        std::fs::write(&script, "#!/bin/sh\nprintf '%s' \"$0\"\n")
            .expect("formatter script should be written");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("formatter script should be made executable");
        assert!(try_symlink_file(&script, &link));

        let in_path = find_executable_in("formatter-link", std::slice::from_ref(&dir));
        let result = run_formatter(FormatterRunOptions {
            command: link.to_string_lossy().to_string(),
            params: None,
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: None,
            allow_shell: None,
        })
        .await;
        let _ = std::fs::remove_dir_all(dir);
        let result = result.expect("symlinked script should run");

        assert_eq!(in_path.as_ref(), Some(&link));
        assert_eq!(
            PathBuf::from(&result.stdout),
            link,
            "stderr={:?} status={:?}",
            result.stderr,
            result.status_code
        );
        assert_eq!(result.status_code, Some(0));
    }

    #[cfg(unix)]
    #[test]
    fn path_lookup_skips_non_executable_file_earlier_in_path() {
        use std::os::unix::fs::PermissionsExt;

        let dir = scratch_dir("exec-bit");
        let earlier = dir.join("earlier");
        let later = dir.join("later");
        std::fs::create_dir_all(&earlier).expect("earlier PATH dir should be created");
        std::fs::create_dir_all(&later).expect("later PATH dir should be created");
        for (directory, mode) in [(&earlier, 0o644), (&later, 0o755)] {
            let file = directory.join("formatter-tool");
            std::fs::write(&file, "#!/bin/sh\n").expect("formatter tool should be written");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode))
                .expect("formatter tool mode should be set");
        }

        let both = find_executable_in("formatter-tool", &[earlier.clone(), later.clone()]);
        let only_earlier = find_executable_in("formatter-tool", std::slice::from_ref(&earlier));
        let _ = std::fs::remove_dir_all(dir);

        assert_eq!(both, Some(later.join("formatter-tool")));
        assert_eq!(only_earlier, None);
    }

    #[tokio::test]
    async fn maps_spawn_failure_to_spawn_failed() {
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rewrite-redis-not-executable-{}-{counter}.txt",
            std::process::id()
        ));
        std::fs::write(&path, "not an executable").expect("non-executable file should be written");

        let err = run_formatter(FormatterRunOptions {
            command: path.to_string_lossy().to_string(),
            params: None,
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: None,
            allow_shell: None,
        })
        .await
        .expect_err("non-executable file should fail to spawn");
        let _ = std::fs::remove_file(path);

        assert!(matches!(
            err,
            ref error if error.code() == ErrorCode::FormatterSpawnFailed
        ));
    }

    #[tokio::test]
    async fn rejects_missing_working_directory() {
        let missing_dir = std::env::temp_dir().join(format!(
            "rewrite-redis-missing-working-dir-{}-{}",
            std::process::id(),
            TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let err = run_formatter(FormatterRunOptions {
            command: rust_exe(),
            params: Some("--version".into()),
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: None,
            max_output_bytes: None,
            working_dir: Some(missing_dir.to_string_lossy().to_string()),
            allow_shell: None,
        })
        .await
        .expect_err("missing working directory should fail");

        assert!(matches!(
            err,
            ref error if error.code() == ErrorCode::FormatterWorkingDirInvalid
        ));
    }

    #[tokio::test]
    async fn treats_empty_working_directory_as_default_temp_dir() {
        let result = run_formatter(FormatterRunOptions {
            command: print_working_dir_command(),
            params: None,
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(8 * 1024),
            working_dir: Some("   ".into()),
            allow_shell: Some(true),
        })
        .await
        .expect("empty working directory should use default temp dir");

        let actual = PathBuf::from(result.stdout.trim())
            .canonicalize()
            .expect("reported working directory should resolve");
        let expected = std::env::temp_dir()
            .canonicalize()
            .expect("temp dir should resolve");
        assert_eq!(actual, expected);
    }

    #[tokio::test]
    #[cfg_attr(windows, serial)]
    async fn returns_timed_out_result_after_killing_process() {
        let started = std::time::Instant::now();
        let result = run_formatter(FormatterRunOptions {
            command: sleep_command(),
            params: None,
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(50),
            max_output_bytes: Some(1024),
            working_dir: None,
            allow_shell: Some(true),
        })
        .await
        .expect("timeout should return recoverable result");
        let elapsed = started.elapsed();

        assert!(result.timed_out);
        assert_eq!(result.status_code, None);
        assert!(
            elapsed < Duration::from_secs(1),
            "timeout cleanup took {elapsed:?}"
        );
    }

    #[tokio::test]
    #[cfg_attr(windows, serial)]
    async fn returns_when_descendant_keeps_output_pipe_open() {
        let started = std::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            run_formatter(FormatterRunOptions {
                command: exits_with_background_pipe_holder_command(),
                params: None,
                value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
                key: None,
                field: None,
                score: None,
                member: None,
                timeout_ms: Some(500),
                max_output_bytes: Some(1024),
                working_dir: None,
                allow_shell: Some(true),
            }),
        )
        .await
        .expect("formatter should not hang on inherited output pipes")
        .expect("formatter should return a recoverable result");
        let elapsed = started.elapsed();

        assert!(result.timed_out || result.status_code == Some(0));
        assert!(
            elapsed < Duration::from_secs(1),
            "formatter waited for descendant pipe holder: {elapsed:?}"
        );
    }

    #[tokio::test]
    #[cfg_attr(windows, serial)]
    async fn keeps_captured_output_when_reader_drain_times_out() {
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            run_formatter(FormatterRunOptions {
                command: marker_then_pipe_holder_command(),
                params: None,
                value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
                key: None,
                field: None,
                score: None,
                member: None,
                timeout_ms: Some(500),
                max_output_bytes: Some(1024),
                working_dir: None,
                allow_shell: Some(true),
            }),
        )
        .await
        .expect("formatter should not hang on inherited output pipes")
        .expect("formatter should return captured output");

        assert!(result.stdout.contains("formatter-marker"));
        assert!(result.timed_out);
        assert!(result.truncated);
    }

    #[tokio::test]
    async fn reader_drain_timeout_does_not_wait_for_non_cooperative_task() {
        let output = Arc::new(Mutex::new(CapturedOutput {
            bytes: b"early output".to_vec(),
            truncated: false,
        }));
        let task = tokio::task::spawn_blocking(|| {
            std::thread::sleep(Duration::from_secs(2));
            Ok(())
        });
        let started = std::time::Instant::now();

        let (output, aborted) =
            join_captured_output_with_timeout(task, output, Duration::from_millis(10))
                .await
                .expect("drain timeout should return fallback output");
        let elapsed = started.elapsed();

        assert!(aborted);
        assert_eq!(output.bytes, b"early output");
        assert!(output.truncated);
        assert!(
            elapsed < Duration::from_millis(500),
            "reader drain waited for natural task completion: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn truncates_output_when_limit_is_exceeded() {
        let result = run_formatter(FormatterRunOptions {
            command: rust_exe(),
            params: Some("--version".into()),
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(5),
            working_dir: None,
            allow_shell: None,
        })
        .await
        .expect("command should run with truncation");

        assert!(result.truncated);
        assert_eq!(result.stdout.len(), 5);
    }

    #[tokio::test]
    async fn truncates_combined_stdout_and_stderr_to_shared_limit() {
        let max_output_bytes = 5;
        let result = run_formatter(FormatterRunOptions {
            command: large_stdout_stderr_command(),
            params: None,
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: Some(5_000),
            max_output_bytes: Some(max_output_bytes),
            working_dir: None,
            allow_shell: Some(true),
        })
        .await
        .expect("command should run with combined output truncation");

        assert!(result.truncated);
        assert!(result.stdout.len() + result.stderr.len() <= max_output_bytes);
    }

    #[tokio::test]
    async fn rejects_shell_style_command_when_shell_is_disabled() {
        let err = run_formatter(FormatterRunOptions {
            command: "cargo --version".into(),
            params: None,
            value_base64: base64::engine::general_purpose::STANDARD.encode(b"unused"),
            key: None,
            field: None,
            score: None,
            member: None,
            timeout_ms: None,
            max_output_bytes: None,
            working_dir: None,
            allow_shell: Some(false),
        })
        .await
        .expect_err("space in executable should fail without shell");

        assert!(matches!(
            err,
            ref error if error.code() == ErrorCode::FormatterCommandNotPath
        ));
    }
}
