use chrono::Local;
use dirs::home_dir;
use globset::{Glob, GlobSet, GlobSetBuilder};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::env;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::State;
use walkdir::WalkDir;

const EN_REPO: &str = "different-ai/openwork";
const ZH_REPO: &str = "xueweizhong/openwork";

#[derive(Default)]
struct AppState {
  english_version: Option<String>,
  chinese_version: Option<String>,
  english_path: Option<PathBuf>,
  chinese_path: Option<PathBuf>,
  workspace_path: Option<PathBuf>,
}

#[derive(Serialize)]
struct UpdateInfo {
  englishVersion: String,
  chineseVersion: String,
  workspacePath: String,
  outputPath: String,
}

#[derive(Serialize)]
struct SyncSummary {
  overwritten: usize,
  added: usize,
  skipped: usize,
}

#[derive(Serialize, Deserialize)]
struct ReleaseInfo {
  tag_name: String,
}

#[tauri::command]
async fn check_updates(state: State<'_, Mutex<AppState>>) -> Result<UpdateInfo, String> {
  ensure_git()?;
  let client = Client::new();
  let english = fetch_latest_release(&client, EN_REPO).await?;
  let chinese = fetch_latest_release(&client, ZH_REPO).await?;

  let cache_dir = get_cache_dir()?;
  let english_path = ensure_repo_cached(&cache_dir, EN_REPO, &english.tag_name)?;
  let chinese_path = ensure_repo_cached(&cache_dir, ZH_REPO, &chinese.tag_name)?;

  let workspace_path = get_workspace_dir()?;
  let output_path = get_output_dir(&english.tag_name)?;

  let mut guard = state.lock().map_err(|_| "State lock failed")?;
  guard.english_version = Some(english.tag_name.clone());
  guard.chinese_version = Some(chinese.tag_name.clone());
  guard.english_path = Some(english_path.clone());
  guard.chinese_path = Some(chinese_path.clone());
  guard.workspace_path = Some(workspace_path.clone());

  Ok(UpdateInfo {
    englishVersion: english.tag_name,
    chineseVersion: chinese.tag_name,
    workspacePath: workspace_path.display().to_string(),
    outputPath: output_path.display().to_string(),
  })
}

#[tauri::command]
async fn sync_localization(state: State<'_, Mutex<AppState>>) -> Result<SyncSummary, String> {
  let guard = state.lock().map_err(|_| "State lock failed")?;
  let english_path = guard
    .english_path
    .as_ref()
    .ok_or("请先检查更新")?
    .clone();
  let chinese_path = guard
    .chinese_path
    .as_ref()
    .ok_or("请先检查更新")?
    .clone();
  let workspace_path = guard
    .workspace_path
    .as_ref()
    .ok_or("请先检查更新")?
    .clone();
  drop(guard);

  if workspace_path.exists() {
    fs::remove_dir_all(&workspace_path).map_err(|e| e.to_string())?;
  }
  fs::create_dir_all(&workspace_path).map_err(|e| e.to_string())?;

  let base_exclude = build_excludes(&[])?;
  copy_tree(&english_path, &workspace_path, &base_exclude, false)?;

  let mut overwritten = 0;
  let mut added = 0;
  let mut skipped = 0;

  let overlay_exclude = build_excludes(&[
    "**/package.json",
    "**/packages/desktop/package.json",
    "**/packages/desktop/src-tauri/tauri.conf.json",
    "**/packages/desktop/src-tauri/Cargo.toml",
    "**/packages/app/package.json",
  ])?;

  for entry in WalkDir::new(&chinese_path).into_iter().filter_map(Result::ok) {
    let path = entry.path();
    if path.is_dir() {
      continue;
    }
    let rel = path.strip_prefix(&chinese_path).map_err(|e| e.to_string())?;
    if overlay_exclude.is_match(rel) {
      skipped += 1;
      continue;
    }
    let target = workspace_path.join(rel);
    if let Some(parent) = target.parent() {
      fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if target.exists() {
      fs::copy(path, &target).map_err(|e| e.to_string())?;
      overwritten += 1;
    } else {
      fs::copy(path, &target).map_err(|e| e.to_string())?;
      added += 1;
    }
  }

  Ok(SyncSummary {
    overwritten,
    added,
    skipped,
  })
}

#[tauri::command]
async fn build_app(
  platform: String,
  state: State<'_, Mutex<AppState>>,
) -> Result<String, String> {
  let guard = state.lock().map_err(|_| "State lock failed")?;
  let workspace_path = guard
    .workspace_path
    .as_ref()
    .ok_or("请先检查更新")?
    .clone();
  let english_version = guard
    .english_version
    .clone()
    .unwrap_or_else(|| "unknown".to_string());
  drop(guard);

  if !workspace_path.join("package.json").exists() {
    return Err("请先完成汉化同步".to_string());
  }

  let mut installed = Vec::new();
  ensure_dependencies(&mut installed)?;
  ensure_brew_path();
  ensure_cargo_path();
  ensure_bun_path();

  let pnpm_path = resolve_command("pnpm")?;

  run_command(
    Command::new(&pnpm_path)
      .current_dir(&workspace_path)
      .arg("install"),
  )?;

  run_command(
    Command::new(&pnpm_path)
      .current_dir(&workspace_path)
      .arg("--filter")
      .arg("@different-ai/openwork")
      .arg("run")
      .arg("prepare:sidecar"),
  )?;

  run_command(
    Command::new(&pnpm_path)
      .current_dir(&workspace_path)
      .arg("-w")
      .arg("build:ui"),
  )?;

  let bundles = if platform == "win" { "msi,exe" } else { "app,dmg" };
  let tauri_conf_path = workspace_path
    .join("packages/desktop/src-tauri/tauri.conf.json");
  let original_tauri_conf = fs::read_to_string(&tauri_conf_path).map_err(|e| e.to_string())?;
  update_before_build_command(&tauri_conf_path, None)?;
  update_updater_artifacts(&tauri_conf_path, false)?;

  let build_result = run_command(
    Command::new(&pnpm_path)
      .current_dir(&workspace_path)
      .arg("--filter")
      .arg("@different-ai/openwork")
      .arg("exec")
      .arg("tauri")
      .arg("build")
      .arg("--bundles")
      .arg(bundles),
  );

  fs::write(&tauri_conf_path, original_tauri_conf).map_err(|e| e.to_string())?;

  build_result?;

  let output_dir = get_output_dir(&english_version)?;
  if output_dir.exists() {
    fs::remove_dir_all(&output_dir).map_err(|e| e.to_string())?;
  }
  fs::create_dir_all(&output_dir).map_err(|e| e.to_string())?;

  let bundle_path = workspace_path
    .join("packages/desktop/src-tauri/target/release/bundle");
  if bundle_path.exists() {
    copy_tree(&bundle_path, &output_dir, &build_excludes(&[])?, true)?;
  }

  let installed_note = if installed.is_empty() {
    "未安装新依赖".to_string()
  } else {
    format!("已自动安装: {}", installed.join(", "))
  };

  Ok(format!(
    "打包完成。输出目录: {}\n{}",
    output_dir.display(),
    installed_note
  ))
}

#[tauri::command]
async fn clean_workspace(state: State<'_, Mutex<AppState>>) -> Result<(), String> {
  let guard = state.lock().map_err(|_| "State lock failed")?;
  let workspace_path = guard
    .workspace_path
    .as_ref()
    .ok_or("未找到工作区")?
    .clone();
  drop(guard);

  if workspace_path.exists() {
    fs::remove_dir_all(&workspace_path).map_err(|e| e.to_string())?;
  }
  Ok(())
}

async fn fetch_latest_release(client: &Client, repo: &str) -> Result<ReleaseInfo, String> {
  let url = format!("https://api.github.com/repos/{repo}/releases/latest");
  let response = client
    .get(url)
    .header("User-Agent", "openwork-localizer")
    .send()
    .await
    .map_err(|e| e.to_string())?;
  if !response.status().is_success() {
    return Err(format!("获取版本失败: {}", response.status()));
  }
  response.json::<ReleaseInfo>().await.map_err(|e| e.to_string())
}

fn get_cache_dir() -> Result<PathBuf, String> {
  let home = home_dir().ok_or("无法获取用户目录")?;
  Ok(home.join(".openwork-localizer/cache"))
}

fn get_workspace_dir() -> Result<PathBuf, String> {
  let home = home_dir().ok_or("无法获取用户目录")?;
  Ok(home.join(".openwork-localizer/workspace"))
}

fn get_output_dir(version: &str) -> Result<PathBuf, String> {
  let home = home_dir().ok_or("无法获取用户目录")?;
  Ok(home.join("Desktop/OpenWork_Builds").join(version))
}

fn ensure_repo_cached(cache_dir: &Path, repo: &str, tag: &str) -> Result<PathBuf, String> {
  let safe_repo = repo.replace('/', "_");
  let target = cache_dir.join(safe_repo).join(tag);
  let repo_path = target.join("repo");

  if repo_path.exists() {
    return Ok(repo_path);
  }

  fs::create_dir_all(&target).map_err(|e| e.to_string())?;

  let url = format!("https://github.com/{repo}.git");
  run_command(
    Command::new("git")
      .arg("clone")
      .arg("--depth")
      .arg("1")
      .arg("--branch")
      .arg(tag)
      .arg(url)
      .arg(&repo_path),
  )?;

  Ok(repo_path)
}

fn build_excludes(extra: &[&str]) -> Result<GlobSet, String> {
  let mut builder = GlobSetBuilder::new();
  let patterns = [
    "**/node_modules/**",
    "**/dist/**",
    "**/target/**",
    "**/.git/**",
    "**/pnpm-lock.yaml",
    "**/*.log",
  ];
  for pattern in patterns {
    builder.add(Glob::new(pattern).map_err(|e| e.to_string())?);
  }
  for pattern in extra {
    builder.add(Glob::new(pattern).map_err(|e| e.to_string())?);
  }
  builder.build().map_err(|e| e.to_string())
}

fn copy_tree(source: &Path, target: &Path, excludes: &GlobSet, allow_missing: bool) -> Result<(), String> {
  if !source.exists() {
    if allow_missing {
      return Ok(());
    }
    return Err(format!("源目录不存在: {}", source.display()));
  }

  for entry in WalkDir::new(source).into_iter().filter_map(Result::ok) {
    let path = entry.path();
    if path.is_dir() {
      continue;
    }
    let rel = path.strip_prefix(source).map_err(|e| e.to_string())?;
    if excludes.is_match(rel) {
      continue;
    }
    let dest = target.join(rel);
    if let Some(parent) = dest.parent() {
      fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::copy(path, dest).map_err(|e| e.to_string())?;
  }
  Ok(())
}

fn ensure_dependencies(installed: &mut Vec<String>) -> Result<(), String> {
  #[cfg(target_os = "macos")]
  {
    ensure_brew_path();
    if !command_exists("brew") {
      run_command(
        Command::new("/bin/bash")
          .arg("-c")
          .arg(
            "NONINTERACTIVE=1 /bin/bash -c \"$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)\"",
          ),
      )?;
      installed.push("brew".to_string());
    }
    let brew = find_brew().ok_or("Homebrew 安装失败或未在 PATH 中")?;
    ensure_brew_path();
    if !command_exists("node") {
      run_command(Command::new(&brew).arg("install").arg("node"))?;
      installed.push("node".to_string());
    }
    if !command_exists("pnpm") {
      run_command(Command::new(&brew).arg("install").arg("pnpm"))?;
      installed.push("pnpm".to_string());
    }
    if !command_exists("bun") {
      let brew_bun = run_command(Command::new(&brew).arg("install").arg("bun"));
      if brew_bun.is_err() {
        ensure_cargo_path();
        install_bun_fallback()?;
        ensure_cargo_path();
        ensure_bun_path();
      }
      installed.push("bun".to_string());
    }
    ensure_bun_path();
    if !command_exists("curl") {
      run_command(Command::new(&brew).arg("install").arg("curl"))?;
      installed.push("curl".to_string());
    }
    if !command_exists("unzip") {
      run_command(Command::new(&brew).arg("install").arg("unzip"))?;
      installed.push("unzip".to_string());
    }
    if !command_exists("tar") {
      run_command(Command::new(&brew).arg("install").arg("tar"))?;
      installed.push("tar".to_string());
    }
    if !command_exists("rustup") {
      run_command(Command::new(&brew).arg("install").arg("rustup"))?;
      run_command(Command::new("rustup-init").arg("-y"))?;
      installed.push("rustup".to_string());
    }
    ensure_cargo_path();
    if !command_exists("cargo") {
      run_command(Command::new("rustup-init").arg("-y"))?;
      installed.push("cargo".to_string());
    }
    if !command_exists("tauri") {
      run_command(Command::new("cargo").arg("install").arg("tauri-cli"))?;
      installed.push("tauri-cli".to_string());
    }
    if !command_exists("git") {
      run_command(Command::new(&brew).arg("install").arg("git"))?;
      installed.push("git".to_string());
    }
  }

  #[cfg(target_os = "windows")]
  {
    if !command_exists("winget") {
      run_command(
        Command::new("powershell")
          .arg("-Command")
          .arg(
            "$p=$env:TEMP+'\\winget.msixbundle'; Invoke-WebRequest -Uri https://aka.ms/getwinget -OutFile $p; Add-AppxPackage -Path $p",
          ),
      )?;
      installed.push("winget".to_string());
    }
    if !command_exists("node") {
      run_command(
        Command::new("winget")
          .arg("install")
          .arg("OpenJS.NodeJS.LTS"),
      )?;
      installed.push("node".to_string());
    }
    if !command_exists("pnpm") {
      run_command(Command::new("winget").arg("install").arg("pnpm.pnpm"))?;
      installed.push("pnpm".to_string());
    }
    if !command_exists("bun") {
      run_command(Command::new("winget").arg("install").arg("Oven-sh.Bun"))?;
      installed.push("bun".to_string());
    }
    if !command_exists("rustup") {
      run_command(
        Command::new("winget")
          .arg("install")
          .arg("Rustlang.Rustup"),
      )?;
      installed.push("rustup".to_string());
    }
    if !command_exists("tauri") {
      run_command(Command::new("cargo").arg("install").arg("tauri-cli"))?;
      installed.push("tauri-cli".to_string());
    }
  }

  Ok(())
}

fn ensure_git() -> Result<(), String> {
  if command_exists("git") {
    return Ok(());
  }

  #[cfg(target_os = "macos")]
  {
    ensure_brew_path();
    if !command_exists("brew") {
      run_command(
        Command::new("/bin/bash")
          .arg("-c")
          .arg(
            "NONINTERACTIVE=1 /bin/bash -c \"$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)\"",
          ),
      )?;
    }
    let brew = find_brew().ok_or("Homebrew 安装失败或未在 PATH 中")?;
    ensure_brew_path();
    run_command(Command::new(&brew).arg("install").arg("git"))?;
  }

  #[cfg(target_os = "windows")]
  {
    if !command_exists("winget") {
      run_command(
        Command::new("powershell")
          .arg("-Command")
          .arg(
            "$p=$env:TEMP+'\\winget.msixbundle'; Invoke-WebRequest -Uri https://aka.ms/getwinget -OutFile $p; Add-AppxPackage -Path $p",
          ),
      )?;
    }
    run_command(Command::new("winget").arg("install").arg("Git.Git"))?;
  }

  Ok(())
}

fn command_exists(command: &str) -> bool {
  #[cfg(target_os = "windows")]
  {
    let status = Command::new("where")
      .arg(command)
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .status();
    return matches!(status, Ok(status) if status.success());
  }

  #[cfg(not(target_os = "windows"))]
  {
    let status = Command::new("which")
      .arg(command)
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .status();
    return matches!(status, Ok(status) if status.success());
  }
}

fn resolve_command(command: &str) -> Result<String, String> {
  #[cfg(target_os = "windows")]
  {
    let output = Command::new("where")
      .arg(command)
      .output()
      .map_err(|e| e.to_string())?;
    if !output.status.success() {
      return Err(format!("未找到命令: {}", command));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().next().unwrap_or("").trim();
    if first.is_empty() {
      return Err(format!("未找到命令: {}", command));
    }
    return Ok(first.to_string());
  }

  #[cfg(not(target_os = "windows"))]
  {
    let output = Command::new("which")
      .arg(command)
      .output()
      .map_err(|e| e.to_string())?;
    if !output.status.success() {
      return Err(format!("未找到命令: {}", command));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().next().unwrap_or("").trim();
    if first.is_empty() {
      return Err(format!("未找到命令: {}", command));
    }
    return Ok(first.to_string());
  }
}

fn find_brew() -> Option<PathBuf> {
  if command_exists("brew") {
    return Some(PathBuf::from("brew"));
  }
  let candidates = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"];
  for path in candidates {
    if Path::new(path).exists() {
      return Some(PathBuf::from(path));
    }
  }
  None
}

fn ensure_brew_path() {
  let mut paths: Vec<String> = env::var("PATH")
    .unwrap_or_default()
    .split(':')
    .map(|s| s.to_string())
    .collect();
  let candidates = ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"];
  for candidate in candidates {
    if !paths.iter().any(|p| p == candidate) {
      paths.push(candidate.to_string());
    }
  }
  let new_path = paths.join(":");
  env::set_var("PATH", new_path);
}

fn ensure_cargo_path() {
  if let Some(home) = home_dir() {
    let cargo_bin = home.join(".cargo/bin");
    let mut paths: Vec<String> = env::var("PATH")
      .unwrap_or_default()
      .split(':')
      .map(|s| s.to_string())
      .collect();
    let cargo_str = cargo_bin.display().to_string();
    if !paths.iter().any(|p| p == &cargo_str) {
      paths.push(cargo_str);
      env::set_var("PATH", paths.join(":"));
    }
  }
}

fn ensure_bun_path() {
  if let Some(home) = home_dir() {
    let bun_bin = home.join(".bun/bin");
    let mut paths: Vec<String> = env::var("PATH")
      .unwrap_or_default()
      .split(':')
      .map(|s| s.to_string())
      .collect();
    let bun_str = bun_bin.display().to_string();
    if !paths.iter().any(|p| p == &bun_str) {
      paths.push(bun_str);
      env::set_var("PATH", paths.join(":"));
    }
  }
}

fn install_bun_fallback() -> Result<(), String> {
  let url = bun_download_url().ok_or("不支持的系统架构，无法下载 bun")?;
  let stamp = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map_err(|e| e.to_string())?
    .as_secs();
  let temp_root = env::temp_dir().join(format!("bun-install-{}", stamp));
  fs::create_dir_all(&temp_root).map_err(|e| e.to_string())?;
  let archive_path = temp_root.join("bun.zip");

  run_command(
    Command::new("curl")
      .arg("-L")
      .arg("--retry")
      .arg("5")
      .arg("--retry-delay")
      .arg("2")
      .arg("--retry-all-errors")
      .arg("-o")
      .arg(&archive_path)
      .arg(url),
  )?;

  run_command(
    Command::new("unzip")
      .arg("-q")
      .arg(&archive_path)
      .arg("-d")
      .arg(&temp_root),
  )?;

  let bun_binary = find_file_named(&temp_root, "bun").ok_or("未找到 bun 可执行文件")?;
  let home = home_dir().ok_or("无法获取用户目录")?;
  let bun_dir = home.join(".bun/bin");
  fs::create_dir_all(&bun_dir).map_err(|e| e.to_string())?;
  let target = bun_dir.join("bun");
  fs::copy(&bun_binary, &target).map_err(|e| e.to_string())?;
  let _ = Command::new("chmod").arg("755").arg(&target).status();
  Ok(())
}

fn bun_download_url() -> Option<&'static str> {
  match (env::consts::OS, env::consts::ARCH) {
    ("macos", "aarch64") | ("macos", "arm64") => {
      Some("https://github.com/oven-sh/bun/releases/latest/download/bun-darwin-aarch64.zip")
    }
    ("macos", "x86_64") => {
      Some("https://github.com/oven-sh/bun/releases/latest/download/bun-darwin-x64.zip")
    }
    _ => None,
  }
}

fn find_file_named(root: &Path, name: &str) -> Option<PathBuf> {
  for entry in WalkDir::new(root).into_iter().filter_map(Result::ok) {
    if entry.file_type().is_file() {
      if let Some(file_name) = entry.file_name().to_str() {
        if file_name == name {
          return Some(entry.path().to_path_buf());
        }
      }
    }
  }
  None
}

fn update_before_build_command(path: &Path, command: Option<&str>) -> Result<(), String> {
  let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
  let mut value: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
  if let Some(build) = value.get_mut("build").and_then(|v| v.as_object_mut()) {
    match command {
      Some(cmd) => {
        build.insert("beforeBuildCommand".to_string(), serde_json::Value::String(cmd.to_string()));
      }
      None => {
        build.remove("beforeBuildCommand");
      }
    }
  }
  let updated = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())? + "\n";
  fs::write(path, updated).map_err(|e| e.to_string())?;
  Ok(())
}

fn update_updater_artifacts(path: &Path, enabled: bool) -> Result<(), String> {
  let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
  let mut value: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
  if let Some(bundle) = value.get_mut("bundle").and_then(|v| v.as_object_mut()) {
    bundle.insert(
      "createUpdaterArtifacts".to_string(),
      serde_json::Value::Bool(enabled),
    );
  }
  let updated = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())? + "\n";
  fs::write(path, updated).map_err(|e| e.to_string())?;
  Ok(())
}

fn run_command(command: &mut Command) -> Result<(), String> {
  let output = command.output().map_err(|e| e.to_string())?;
  if output.status.success() {
    return Ok(());
  }
  let stdout = String::from_utf8_lossy(&output.stdout);
  let stderr = String::from_utf8_lossy(&output.stderr);
  Err(format!(
    "命令执行失败: {:?}\nstdout: {}\nstderr: {}",
    command, stdout, stderr
  ))
}

fn main() {
  let state = Mutex::new(AppState::default());
  let now = Local::now();
  println!("OpenWork Localizer started at {}", now.format("%F %T"));

  tauri::Builder::default()
    .manage(state)
    .invoke_handler(tauri::generate_handler![
      check_updates,
      sync_localization,
      build_app,
      clean_workspace
    ])
    .run(tauri::generate_context!())
    .expect("error while running tauri application");
}
