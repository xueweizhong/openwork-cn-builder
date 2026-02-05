import { invoke } from "@tauri-apps/api/core";

type UpdateInfo = {
  englishVersion: string;
  chineseVersion: string;
  workspacePath: string;
  outputPath: string;
};

type SyncSummary = {
  overwritten: number;
  added: number;
  skipped: number;
};

const enVersion = document.getElementById("enVersion") as HTMLDivElement;
const zhVersion = document.getElementById("zhVersion") as HTMLDivElement;
const statusBadge = document.getElementById("statusBadge") as HTMLDivElement;
const workspacePath = document.getElementById("workspacePath") as HTMLDivElement;
const outputPath = document.getElementById("outputPath") as HTMLDivElement;
const checkUpdatesBtn = document.getElementById("checkUpdates") as HTMLButtonElement;
const startPipelineBtn = document.getElementById("startPipeline") as HTMLButtonElement;
const cleanWorkspaceBtn = document.getElementById("cleanWorkspace") as HTMLButtonElement;
const logBox = document.getElementById("logBox") as HTMLPreElement;
const syncSummary = document.getElementById("syncSummary") as HTMLDivElement;
const pipelineSteps = document.getElementById("pipelineSteps") as HTMLDivElement;

const setStatus = (text: string) => {
  statusBadge.textContent = text;
};

const appendLog = (line: string) => {
  logBox.textContent += `${line}\n`;
  logBox.scrollTop = logBox.scrollHeight;
};

const setBusy = (busy: boolean) => {
  checkUpdatesBtn.disabled = busy;
  startPipelineBtn.disabled = busy;
  cleanWorkspaceBtn.disabled = busy;
};

const setStepStatus = (step: string, status: "active" | "done" | "error" | "reset") => {
  const el = pipelineSteps.querySelector<HTMLDivElement>(`[data-step="${step}"]`);
  if (!el) return;
  el.classList.remove("active", "done", "error");
  if (status !== "reset") {
    el.classList.add(status);
  }
};

const resetSteps = () => {
  const items = pipelineSteps.querySelectorAll<HTMLDivElement>(".step");
  items.forEach((item) => item.classList.remove("active", "done", "error"));
};

const getPlatform = () => {
  const selected = document.querySelector<HTMLInputElement>("input[name=platform]:checked");
  return selected?.value === "win" ? "win" : "mac";
};

checkUpdatesBtn.addEventListener("click", async () => {
  setBusy(true);
  setStatus("检查更新中...");
  appendLog("开始检查最新版本...");
  try {
    const result = await invoke<UpdateInfo>("check_updates");
    enVersion.textContent = result.englishVersion;
    zhVersion.textContent = result.chineseVersion;
    workspacePath.textContent = result.workspacePath;
    outputPath.textContent = result.outputPath;
    appendLog(`英文版本: ${result.englishVersion}`);
    appendLog(`中文版本: ${result.chineseVersion}`);
    setStatus("版本已更新");
  } catch (error) {
    appendLog(`检查更新失败: ${String(error)}`);
    setStatus("检查失败");
  } finally {
    setBusy(false);
  }
});

startPipelineBtn.addEventListener("click", async () => {
  setBusy(true);
  resetSteps();
  setStatus("运行中...");
  try {
    setStepStatus("check", "active");
    appendLog("开始检查最新版本...");
    const update = await invoke<UpdateInfo>("check_updates");
    enVersion.textContent = update.englishVersion;
    zhVersion.textContent = update.chineseVersion;
    workspacePath.textContent = update.workspacePath;
    outputPath.textContent = update.outputPath;
    appendLog(`英文版本: ${update.englishVersion}`);
    appendLog(`中文版本: ${update.chineseVersion}`);
    setStepStatus("check", "done");

    setStepStatus("sync", "active");
    appendLog("开始汉化同步...");
    const sync = await invoke<SyncSummary>("sync_localization");
    syncSummary.textContent = `覆盖 ${sync.overwritten} 个文件，新增 ${sync.added} 个文件，跳过 ${sync.skipped} 个文件。`;
    appendLog("汉化完成。");
    setStepStatus("sync", "done");

    setStepStatus("deps", "active");
    appendLog("开始自动安装依赖并打包...");
    const platform = getPlatform();
    setStepStatus("deps", "done");

    setStepStatus("build", "active");
    const result = await invoke<string>("build_app", { platform });
    appendLog(result);
    if (result.includes("输出目录:")) {
      const match = result.match(/输出目录:\s*(.*)/);
      if (match?.[1]) {
        outputPath.textContent = match[1].trim();
      }
    }
    setStepStatus("build", "done");
    setStepStatus("done", "done");
    setStatus("完成");
  } catch (error) {
    appendLog(`流程失败: ${String(error)}`);
    setStatus("失败");
    const active = pipelineSteps.querySelector<HTMLDivElement>(".step.active");
    if (active) {
      active.classList.remove("active");
      active.classList.add("error");
    }
  } finally {
    setBusy(false);
  }
});

cleanWorkspaceBtn.addEventListener("click", async () => {
  setBusy(true);
  setStatus("清理中...");
  appendLog("开始清理构建工作区...");
  try {
    await invoke("clean_workspace");
    appendLog("工作区已清理。");
    setStatus("已清理");
  } catch (error) {
    appendLog(`清理失败: ${String(error)}`);
    setStatus("清理失败");
  } finally {
    setBusy(false);
  }
});
