import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  Bot,
  Cpu,
  Mic,
  MicOff,
  Play,
  RefreshCw,
  RotateCw,
  Send,
  Settings,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import {
  agentAbort,
  agentApproveStep,
  agentGetActivePlan,
  agentGetConfig,
  agentClearApiKey,
  agentHasApiKey,
  agentIssueApprovalNonce,
  agentRejectStep,
  agentSendPrompt,
  agentUpdateConfig,
  voiceStartCapture,
  voiceStopCapture,
} from "../lib/ipc";
import { AgentConfig, LlmProviderType, TaskPlan } from "../types";
import { PlanStepCard } from "./PlanStepCard";
import { VoiceWaveform } from "./VoiceWaveform";
import { LinearButton, LinearCard } from "./linear";

const PROVIDER_LABELS: Record<LlmProviderType, string> = {
  sovereign_offline: "the offline planner",
  ollama: "local Ollama",
  claude: "Anthropic Claude",
  openai: "OpenAI",
};

/** Mirrors AgentConfig::default_model in app/src-tauri/src/agent.rs. */
const DEFAULT_MODELS: Record<LlmProviderType, string> = {
  sovereign_offline: "offline-planner",
  ollama: "llama3.1:latest",
  claude: "claude-sonnet-4-5",
  openai: "gpt-4o-mini",
};

function formatBytes(bytes?: number | null): string {
  if (!bytes || bytes === 0) return "0 B";
  const k = 1024;
  const sizes = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.floor(Math.log(Math.abs(bytes)) / Math.log(k));
  return `${parseFloat((bytes / Math.pow(k, i)).toFixed(1))} ${sizes[i]}`;
}

export function AgentDrawer({
  isOpen,
  onClose,
  onTriggerToast,
}: {
  isOpen: boolean;
  onClose: () => void;
  onTriggerToast: (msg: string) => void;
}) {
  const [prompt, setPrompt] = useState("");
  const [activePlan, setActivePlan] = useState<TaskPlan | null>(null);
  const [planning, setPlanning] = useState(false);
  const [executing, setExecuting] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [apiKeyDraft, setApiKeyDraft] = useState("");
  const [hasStoredKey, setHasStoredKey] = useState(false);
  const [config, setConfig] = useState<AgentConfig>({
    provider: "sovereign_offline",
    endpoint: "http://localhost:11434",
    model: "llama3.1:latest",
    apiKey: null,
  });

  const [isListening, setIsListening] = useState(false);
  const [audioLevels, setAudioLevels] = useState<number[]>(new Array(16).fill(0.08));

  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (isOpen) {
      agentGetConfig().then(setConfig).catch(() => {});
      agentGetActivePlan().then(setActivePlan).catch(() => {});
      agentHasApiKey(config.provider)
        .then(setHasStoredKey)
        .catch(() => setHasStoredKey(false));
      setTimeout(() => inputRef.current?.focus(), 150);
    } else if (isListening) {
      voiceStopCapture().catch(() => {});
      setIsListening(false);
    }
  }, [isOpen]);

  useEffect(() => {
    const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
    if (!inTauri) return;

    let unlisten: (() => void) | undefined;
    listen<{ type?: string; payload?: number[] }>("evt://voice/event", (event) => {
      if (event.payload?.type === "Waveform" && Array.isArray(event.payload.payload)) {
        setAudioLevels(event.payload.payload);
      } else if (event.payload?.type === "UtteranceReady") {
        voiceStopCapture()
          .then((text) => {
            if (text && text.trim()) {
              setPrompt(text);
              onTriggerToast(`Voice preview: "${text}"`);
            }
          })
          .catch(() => {})
          .finally(() => setIsListening(false));
      } else if (event.payload?.type === "Finished") {
        setIsListening(false);
      }
    }).then((fn) => {
      unlisten = fn;
    });

    return () => {
      if (unlisten) unlisten();
    };
  }, [onTriggerToast]);

  const handleToggleVoice = async () => {
    if (isListening) {
      try {
        const text = await voiceStopCapture();
        if (text && text.trim()) {
          setPrompt(text);
          onTriggerToast(`Voice preview captured: "${text}"`);
        }
      } catch (err: unknown) {
        onTriggerToast(`Voice stop error: ${err}`);
      } finally {
        setIsListening(false);
      }
    } else {
      try {
        await voiceStartCapture();
        setIsListening(true);
        onTriggerToast("Voice preview active (Ctrl+Space to stop)");
      } catch (err: unknown) {
        onTriggerToast(`Voice capture error: ${err}`);
        setIsListening(false);
      }
    }
  };

  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.ctrlKey && e.code === "Space" && isOpen) {
        e.preventDefault();
        handleToggleVoice();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [isOpen, isListening]);

  const handleSend = async (textToSend?: string) => {
    const query = (textToSend || prompt).trim();
    if (!query) return;

    setPlanning(true);
    setPrompt("");
    try {
      const plan = await agentSendPrompt(query);
      setActivePlan(plan);
      onTriggerToast(`Task Sheet #${plan.plan_id} generated.`);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      onTriggerToast(`Planning error: ${msg}`);
    } finally {
      setPlanning(false);
    }
  };

  const handleApprove = async (stepIndex: number) => {
    if (!activePlan) return;
    setExecuting(true);
    try {
      // The backend mints the approval nonce; the UI only carries it.
      const nonce = await agentIssueApprovalNonce(activePlan.plan_id, stepIndex);
      await agentApproveStep(activePlan.plan_id, stepIndex, nonce);
      onTriggerToast(`Step #${stepIndex + 1} approved & executed.`);
      const updated = await agentGetActivePlan();
      setActivePlan(updated);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      onTriggerToast(`Step execution failed: ${msg}`);
    } finally {
      setExecuting(false);
    }
  };

  const handleReject = async (stepIndex: number) => {
    if (!activePlan) return;
    try {
      await agentRejectStep(activePlan.plan_id, stepIndex);
      onTriggerToast(`Step #${stepIndex + 1} rejected.`);
      const updated = await agentGetActivePlan();
      setActivePlan(updated);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      onTriggerToast(`Step rejection failed: ${msg}`);
    }
  };

  const handleExecuteAllApproved = async () => {
    if (!activePlan) return;
    setExecuting(true);
    try {
      // Only Tier 1 (read-only) steps may run in bulk. Tier 2/3 steps each
      // need their own explicit approval in their card — minting nonces
      // for every pending step here turned "execute all" into an
      // auto-approve-all bypass of the human gate.
      let executed = 0;
      let needsApproval = 0;
      for (const step of activePlan.steps) {
        if (step.status !== "pending" && step.status !== "waiting_approval") {
          continue;
        }
        if (step.risk_tier !== 1) {
          needsApproval += 1;
          continue;
        }
        const nonce = await agentIssueApprovalNonce(activePlan.plan_id, step.step_index);
        await agentApproveStep(activePlan.plan_id, step.step_index, nonce);
        executed += 1;
      }
      onTriggerToast(
        needsApproval > 0
          ? `Executed ${executed} safe step(s); ${needsApproval} step(s) still need individual approval.`
          : "All approved steps executed"
      );
      const updated = await agentGetActivePlan();
      setActivePlan(updated);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      onTriggerToast(`Execution failed: ${msg}`);
    } finally {
      setExecuting(false);
    }
  };

  const handleSaveApiKey = async () => {
    const key = apiKeyDraft.trim();
    if (!key) return;
    try {
      await agentUpdateConfig({ ...config, apiKey: key });
      setHasStoredKey(true);
      setApiKeyDraft("");
      onTriggerToast("API key stored in the Secret Service");
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      onTriggerToast(`Could not store the key: ${msg}`);
    }
  };

  const handleClearApiKey = async () => {
    try {
      await agentClearApiKey(config.provider);
      setHasStoredKey(false);
      setApiKeyDraft("");
      onTriggerToast("Stored API key removed");
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      onTriggerToast(`Could not remove the key: ${msg}`);
    }
  };

  const handleAbort = async () => {
    await agentAbort();
    setActivePlan(null);
    onTriggerToast("Agent plan aborted and locks dropped.");
  };

  const handleSaveConfig = async (newProvider: LlmProviderType, newModel?: string) => {
    const model = newModel ?? DEFAULT_MODELS[newProvider];
    const updated: AgentConfig = {
      ...config,
      provider: newProvider,
      model,
    };
    setConfig(updated);
    await agentUpdateConfig(updated);
    setHasStoredKey(false);
    setApiKeyDraft("");
    if (newProvider !== "sovereign_offline") {
      agentHasApiKey(newProvider)
        .then(setHasStoredKey)
        .catch(() => setHasStoredKey(false));
    }
    setSettingsOpen(false);
    onTriggerToast(`Agent provider set to ${PROVIDER_LABELS[newProvider]}.`);
  };

  if (!isOpen) return null;

  return (
    <aside
      aria-label="Starship Agent Drawer"
      className="w-96 shrink-0 border-l border-[var(--border)] bg-[var(--bg-surface)] flex flex-col select-none h-full z-40"
    >
      {/* Header */}
      <div className="h-11 shrink-0 border-b border-border px-4 flex items-center justify-between bg-surface-2">
        <div className="flex items-center gap-2">
          <span className="size-2 rounded-full bg-sky" aria-hidden="true" />
          <span className="text-[13px] font-semibold text-fg">
            Starship Agent
          </span>
          <button
            type="button"
            onClick={() => setSettingsOpen(!settingsOpen)}
            className="inline-flex items-center gap-1 text-[11px] bg-surface border border-border px-2 py-0.5 rounded text-primary-text hover:border-border-strong transition-colors duration-150 cursor-pointer"
          >
            <span>
              {config.provider === "sovereign_offline"
                ? "Sovereign"
                : config.provider === "ollama"
                ? "Ollama"
                : config.provider}
            </span>
            <Settings className="size-3" aria-hidden="true" />
          </button>
        </div>

        <button
          type="button"
          onClick={onClose}
          className="size-7 inline-flex items-center justify-center rounded-md text-muted hover:text-fg hover:bg-hover transition-colors duration-150 cursor-pointer"
          aria-label="Close drawer"
        >
          <X className="size-4" aria-hidden="true" />
        </button>
      </div>

      {/* Settings Dropdown */}
      {settingsOpen && (
        <div className="p-4 border-b border-border bg-surface-2 space-y-3 text-xs">
          <div className="font-semibold text-fg flex items-center justify-between">
            <span>LLM Provider Configuration</span>
            <span className="text-[11px] text-muted font-mono">
              Keys in Secret Service
            </span>
          </div>

          <div className="space-y-1.5">
            <label className="text-xs text-muted block">Provider Engine:</label>
            <div className="grid grid-cols-2 gap-2">
              <button
                type="button"
                onClick={() => handleSaveConfig("sovereign_offline", "offline-planner")}
                className={`p-2.5 rounded-md border text-left cursor-pointer transition-colors duration-150 ${
                  config.provider === "sovereign_offline"
                    ? "bg-primary-tint border-primary text-primary-text font-medium"
                    : "bg-surface border-border text-muted hover:text-fg"
                }`}
              >
                <div className="font-semibold text-xs">Sovereign Rule-based</div>
                <div className="text-[11px] text-faint">Offline · Sub-second</div>
              </button>

              <button
                type="button"
                onClick={() => handleSaveConfig("ollama", "llama3.1:latest")}
                className={`p-2.5 rounded-md border text-left cursor-pointer transition-colors duration-150 ${
                  config.provider === "ollama"
                    ? "bg-primary-tint border-primary text-primary-text font-medium"
                    : "bg-surface border-border text-muted hover:text-fg"
                }`}
              >
                <div className="font-semibold text-xs">Local Ollama</div>
                <div className="text-[11px] text-faint">localhost:11434</div>
              </button>

              <button
                type="button"
                onClick={() => handleSaveConfig("claude")}
                className={`p-2.5 rounded-md border text-left cursor-pointer transition-colors duration-150 ${
                  config.provider === "claude"
                    ? "bg-primary-tint border-primary text-primary-text font-medium"
                    : "bg-surface border-border text-muted hover:text-fg"
                }`}
              >
                <div className="font-semibold text-xs">Anthropic Claude</div>
                <div className="text-[11px] text-faint">Tool calling · api key</div>
              </button>

              <button
                type="button"
                onClick={() => handleSaveConfig("openai")}
                className={`p-2.5 rounded-md border text-left cursor-pointer transition-colors duration-150 ${
                  config.provider === "openai"
                    ? "bg-primary-tint border-primary text-primary-text font-medium"
                    : "bg-surface border-border text-muted hover:text-fg"
                }`}
              >
                <div className="font-semibold text-xs">OpenAI</div>
                <div className="text-[11px] text-faint">Function calling · api key</div>
              </button>
            </div>
          </div>

          {config.provider !== "sovereign_offline" && (
            <div className="space-y-1.5 pt-1">
              <label htmlFor="agent-api-key" className="text-xs text-muted block">
                API key
              </label>
              <div className="flex gap-2">
                <input
                  id="agent-api-key"
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  value={apiKeyDraft}
                  onChange={(e) => setApiKeyDraft(e.target.value)}
                  placeholder={
                    hasStoredKey ? "Key stored — enter a new one to replace" : "sk-..."
                  }
                  className="flex-1 px-2.5 py-1.5 rounded-md bg-surface border border-border text-xs text-fg outline-none focus:border-primary transition-colors duration-150"
                />
                <LinearButton
                  variant="primary"
                  size="sm"
                  disabled={!apiKeyDraft.trim()}
                  onClick={handleSaveApiKey}
                >
                  {hasStoredKey ? "Replace" : "Store"}
                </LinearButton>
                {hasStoredKey && (
                  <LinearButton
                    variant="secondary"
                    size="sm"
                    onClick={handleClearApiKey}
                  >
                    Clear
                  </LinearButton>
                )}
              </div>
              <p className="text-[11px] text-faint leading-relaxed">
                Stored in the Linux Secret Service (GNOME Keyring or KDE Wallet), not in
                this app's files. It is never shown back to you once stored.
              </p>
            </div>
          )}
        </div>
      )}

      {/* Content Area */}
      <div className="flex-1 overflow-y-auto p-4 space-y-4">
        {!activePlan && (
          <div className="space-y-4">
            <LinearCard level={1} className="p-4 space-y-2.5 bg-surface-2">
              <div className="flex items-center gap-2 text-fg font-semibold text-xs">
                <Bot className="size-4 text-primary-text" aria-hidden="true" />
                <span>Maintenance Companion</span>
              </div>
              <p className="text-xs text-muted leading-relaxed">
                Describe what you need in plain English. Intents decompose into structured Task
                Sheets with approval gates before touching your disk.
              </p>
              <div className="pt-1 flex items-center gap-1.5 text-[11px] text-sky-text">
                <ShieldCheck className="size-3.5 shrink-0" aria-hidden="true" />
                <span>Protected paths &amp; browser passwords shielded</span>
              </div>
            </LinearCard>

            {/* Suggested Action Chips */}
            <div className="space-y-1.5">
              <div className="text-xs font-medium uppercase tracking-wider text-muted px-1">
                Suggested Actions
              </div>
              <div className="space-y-1.5">
                {[
                  {
                    icon: <Trash2 className="size-3.5 text-primary-text" />,
                    text: "Free up 5 GB of disk space",
                  },
                  {
                    icon: <AlertTriangle className="size-3.5 text-amber" />,
                    text: "Audit and purge orphan packages",
                  },
                  {
                    icon: <Cpu className="size-3.5 text-sky" />,
                    text: "Check why my machine is running hot",
                  },
                  {
                    icon: <RefreshCw className="size-3.5 text-sky" />,
                    text: "Restore files from last cleanup",
                  },
                ].map((item) => (
                  <button
                    key={item.text}
                    type="button"
                    onClick={() => handleSend(item.text)}
                    className="w-full px-3 py-2.5 rounded-md bg-surface-2 border border-border hover:border-border-strong text-left text-xs flex items-center gap-2.5 transition-colors duration-150 cursor-pointer text-muted hover:text-fg"
                  >
                    {item.icon}
                    <span>{item.text}</span>
                  </button>
                ))}
              </div>
            </div>
          </div>
        )}

        {activePlan && (
          <div className="space-y-3.5">
            <LinearCard level={1} className="p-3.5 space-y-2 bg-surface-2">
              <div className="flex items-center justify-between text-xs font-mono">
                <span className="text-primary-text font-medium">
                  Task Sheet #{activePlan.plan_id}
                </span>
                {activePlan.total_disk_delta_bytes !== 0 && (
                  <span className="text-sky-text font-medium tabular-nums">
                    Est. {formatBytes(activePlan.total_disk_delta_bytes)}
                  </span>
                )}
              </div>
              <div className="text-xs text-[var(--text-muted)] line-clamp-2 font-sans">
                "{activePlan.user_intent}"
              </div>
              {activePlan.planner_fallback && (
                <div className="text-[11px] text-amber">
                  The configured AI planner was unavailable; this plan came from the offline planner.
                </div>
              )}
            </LinearCard>

            <div className="space-y-2.5">
              {activePlan.steps.map((step) => (
                <PlanStepCard
                  key={step.step_id}
                  step={step}
                  onApprove={handleApprove}
                  onReject={handleReject}
                  executing={executing}
                />
              ))}
            </div>

            <div className="pt-2 flex items-center justify-between gap-2">
              <LinearButton variant="danger" size="sm" onClick={handleAbort}>
                Abort Plan
              </LinearButton>

              <LinearButton
                variant="primary"
                size="sm"
                onClick={handleExecuteAllApproved}
                disabled={executing}
              >
                {executing ? (
                  <RotateCw className="size-3.5 animate-spin" aria-hidden="true" />
                ) : (
                  <Play className="size-3.5" aria-hidden="true" />
                )}
                <span>Execute Approved</span>
              </LinearButton>
            </div>
          </div>
        )}
      </div>

      {/* Input / Chat Bar */}
      <div className="p-3 border-t border-[var(--border)] bg-[var(--bg-surface-2)] space-y-2">
        {isListening && (
          <div className="flex items-center justify-between gap-3 p-2 rounded-md bg-surface border border-border">
            <div className="flex items-center gap-2 text-xs font-medium text-fg">
              <span className="size-2 rounded-full bg-red" aria-hidden="true" />
              <span>Preview</span>
            </div>
            <VoiceWaveform
              levels={audioLevels}
              isActive={isListening}
              className="flex-1 max-w-[180px]"
            />
            <LinearButton variant="secondary" size="sm" onClick={handleToggleVoice}>
              Done
            </LinearButton>
          </div>
        )}

        <form
          onSubmit={(e) => {
            e.preventDefault();
            handleSend();
          }}
          className="flex items-center gap-1.5 bg-surface border border-border rounded-md p-1 focus-within:border-[var(--primary)] transition-colors duration-150"
        >
          <button
            type="button"
            onClick={handleToggleVoice}
            disabled={planning}
            className={`size-8 rounded-md flex items-center justify-center transition-colors duration-150 cursor-pointer border ${
              isListening
                ? "bg-chip-red border-red text-red-text"
                : "bg-surface-2 border-border text-muted hover:text-fg"
            }`}
            title="Voice Dictation Preview (Ctrl + Space)"
            aria-label={isListening ? "Stop voice preview" : "Start voice dictation preview"}
          >
            {isListening ? <MicOff className="size-3.5" /> : <Mic className="size-3.5" />}
          </button>

          <input
            ref={inputRef}
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            disabled={planning}
            placeholder={
              isListening
                ? "Voice preview active..."
                : planning
                ? "Generating Task Sheet..."
                : "Ask the agent"
            }
            aria-label="Prompt input"
            className="flex-1 bg-transparent border-0 outline-none px-2 text-xs text-fg placeholder:text-faint"
          />

          <button
            type="submit"
            disabled={planning || !prompt.trim()}
            aria-label="Send prompt"
            className="size-8 rounded-md bg-primary text-primary-fg flex items-center justify-center hover:bg-primary-hover disabled:opacity-40 transition-colors duration-150 cursor-pointer"
          >
            {planning ? (
              <RotateCw className="size-3.5 animate-spin" aria-hidden="true" />
            ) : (
              <Send className="size-3.5" aria-hidden="true" />
            )}
          </button>
        </form>

        <div className="flex items-center justify-between gap-2 text-[11px] text-[var(--text-faint)] px-0.5 whitespace-nowrap">
          <div className="flex items-center gap-1.5">
            <span>Voice (Preview):</span>
            <kbd className="font-mono border border-[var(--border)] px-1 rounded bg-[var(--bg-surface)]">
              Ctrl+Space
            </kbd>
          </div>
          <div className="flex items-center gap-1.5">
            <span>Toggle:</span>
            <kbd className="font-mono border border-[var(--border)] px-1 rounded bg-[var(--bg-surface)]">
              Ctrl+Shift+A
            </kbd>
          </div>
        </div>
      </div>
    </aside>
  );
}
