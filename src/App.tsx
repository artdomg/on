import { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CalendarClock,
  Check,
  CheckCircle2,
  ChevronDown,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  KeyRound,
  Lock,
  LockOpen,
  LogIn,
  MessageSquare,
  Power,
  Radio,
  RefreshCw,
  Trash2,
  Users,
  Zap,
} from "lucide-react";
import {
  clearLogs,
  disconnectSlack,
  disconnectTeams,
  getConfig,
  getState,
  openSlackLogin,
  openTeamsLogin,
  saveConfig,
  showTeamsWindow,
  startEngine,
  stopEngine,
  subscribeEngineState,
  subscribeSlackLogin,
  subscribeTeamsLogin,
  testSlackConnection,
} from "./api";
import type { AppConfig, EngineSnapshot, ServiceLoginEvent } from "./types";

type TabId = "control" | "connection" | "schedule";

const DURATION_OPTIONS: { label: string; minutes: number | null }[] = [
  { label: "Indefinido", minutes: null },
  { label: "1 h", minutes: 60 },
  { label: "2 h", minutes: 120 },
  { label: "4 h", minutes: 240 },
];

const WEEKDAYS = [
  { id: 1, label: "L" },
  { id: 2, label: "M" },
  { id: 3, label: "X" },
  { id: 4, label: "J" },
  { id: 5, label: "V" },
  { id: 6, label: "S" },
  { id: 7, label: "D" },
];

const DEVTOOLS_SNIPPET =
  "JSON.parse(localStorage.localConfig_v2).teams[Object.keys(JSON.parse(localStorage.localConfig_v2).teams)[0]].token";

function formatRemaining(expiresAt: string | null, nowMs: number): string | null {
  if (!expiresAt) return null;
  const diffSec = Math.max(0, Math.floor((Date.parse(expiresAt) - nowMs) / 1000));
  const hrs = Math.floor(diffSec / 3600);
  const mins = Math.floor((diffSec % 3600) / 60);
  const secs = diffSec % 60;
  if (hrs > 0) {
    return `${hrs}h ${String(mins).padStart(2, "0")}m`;
  }
  return `${mins}m ${String(secs).padStart(2, "0")}s`;
}

function formatElapsed(startedAt: string | null, nowMs: number): string | null {
  if (!startedAt) return null;
  const diffSec = Math.max(0, Math.floor((nowMs - Date.parse(startedAt)) / 1000));
  const hrs = Math.floor(diffSec / 3600);
  const mins = Math.floor((diffSec % 3600) / 60);
  const secs = diffSec % 60;
  if (hrs > 0) {
    return `${hrs}h ${String(mins).padStart(2, "0")}m`;
  }
  if (mins > 0) {
    return `${mins}m ${String(secs).padStart(2, "0")}s`;
  }
  return `${secs}s`;
}

function translateTeamsPresence(raw: string | null): string {
  switch ((raw || "").toLowerCase()) {
    case "available":
    case "availableidle":
      return "Disponible";
    case "busy":
    case "busyidle":
      return "Ocupado";
    case "donotdisturb":
      return "No molestar";
    case "berightback":
      return "Vuelvo enseguida";
    case "away":
      return "Ausente";
    case "offline":
      return "Sin conexión";
    default:
      return "Disponible";
  }
}

export function App() {
  const [tab, setTab] = useState<TabId>("control");
  const [snapshot, setSnapshot] = useState<EngineSnapshot | null>(null);
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [durationMinutes, setDurationMinutes] = useState<number | null>(null);
  const [nowMs, setNowMs] = useState<number>(() => Date.now());

  // Guided sign-in state
  const [slackLoginEvent, setSlackLoginEvent] = useState<ServiceLoginEvent | null>(null);
  const [teamsLoginEvent, setTeamsLoginEvent] = useState<ServiceLoginEvent | null>(null);
  const [launchingSlack, setLaunchingSlack] = useState(false);
  const [launchingTeams, setLaunchingTeams] = useState(false);

  // Manual Slack advanced form state
  const [showToken, setShowToken] = useState(false);
  const [showCookie, setShowCookie] = useState(false);
  const [verifying, setVerifying] = useState(false);
  const [verifyFeedback, setVerifyFeedback] = useState<{
    kind: "success" | "error";
    text: string;
  } | null>(null);
  const [copiedSnippet, setCopiedSnippet] = useState(false);

  useEffect(() => {
    let unlistenState: (() => void) | undefined;
    let unlistenSlack: (() => void) | undefined;
    let unlistenTeams: (() => void) | undefined;

    Promise.all([getState(), getConfig()]).then(([snap, cfg]) => {
      setSnapshot(snap);
      setConfig(cfg);
    });

    subscribeEngineState((next) => setSnapshot(next)).then((fn) => {
      unlistenState = fn;
    });

    subscribeSlackLogin((ev) => {
      setSlackLoginEvent(ev);
      if (ev.status === "connected") {
        getConfig().then(setConfig);
        setTab("control");
      }
      if (ev.status === "closed") {
        setSlackLoginEvent(null);
      }
    }).then((fn) => {
      unlistenSlack = fn;
    });

    subscribeTeamsLogin((ev) => {
      setTeamsLoginEvent(ev);
      if (ev.status === "connected") {
        getConfig().then(setConfig);
        setTab("control");
      }
      if (ev.status === "closed") {
        setTeamsLoginEvent(null);
      }
    }).then((fn) => {
      unlistenTeams = fn;
    });

    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => {
      window.clearInterval(timer);
      if (unlistenState) unlistenState();
      if (unlistenSlack) unlistenSlack();
      if (unlistenTeams) unlistenTeams();
    };
  }, []);

  const hasSlack = Boolean(config?.token.trim());
  const hasTeams = Boolean(config?.teamsConnected);
  const hasAnyService = hasSlack || hasTeams;

  const dotState = useMemo(() => {
    if (!snapshot || !snapshot.active) return "idle";
    if (snapshot.connectionStatus === "connected") return "connected";
    if (snapshot.connectionStatus === "error") return "error";
    return "warn";
  }, [snapshot]);

  const titlebarStatus = useMemo(() => {
    if (!snapshot || !snapshot.active) return "En pausa";
    const sOk = snapshot.slackStatus === "connected";
    const tOk = snapshot.teamsStatus === "connected";
    if (sOk && tOk) return "Slack y Teams";
    if (sOk) return "Slack activo";
    if (tOk) return "Teams activo";
    switch (snapshot.connectionStatus) {
      case "connecting":
        return "Conectando";
      case "reconnecting":
        return "Reconectando";
      case "keep_awake_only":
        return "Solo energía";
      case "error":
        return "Error";
      default:
        return "Activo";
    }
  }, [snapshot]);

  const heroTitle = useMemo(() => {
    if (!snapshot || !snapshot.active) return "Presencia en pausa";
    const sOk = snapshot.slackStatus === "connected";
    const tOk = snapshot.teamsStatus === "connected";
    if (sOk && tOk) return "Slack y Teams activos";
    if (sOk) return "Slack activo";
    if (tOk) return "Teams activo";
    switch (snapshot.connectionStatus) {
      case "connecting":
        return "Conectando sesiones";
      case "reconnecting":
        return "Reconectando";
      case "keep_awake_only":
        return "Equipo despierto";
      case "error":
        return "Revisa tu conexión";
      default:
        return "Presencia activa";
    }
  }, [snapshot]);

  const heroSubtitle = useMemo(() => {
    if (!snapshot || !config) return "Cargando estado del sistema...";
    const parts: string[] = [];
    if (hasSlack && config.slackEnabled) {
      parts.push(
        snapshot.identity ? `Slack (@${snapshot.identity.user})` : "Slack"
      );
    }
    if (hasTeams && config.teamsEnabled) {
      const tLabel =
        snapshot.teamsIdentity?.email ||
        config.teamsUserEmail ||
        snapshot.teamsIdentity?.name ||
        config.teamsUserName;
      parts.push(tLabel ? `Teams (${tLabel})` : "Teams");
    }

    if (parts.length === 0) {
      return "Conecta Slack o Microsoft Teams para funcionar al bloquear la Mac";
    }
    if (snapshot.active) {
      return parts.join(" · ");
    }
    return `Listo para ${parts.join(" y ")}`;
  }, [snapshot, config, hasSlack, hasTeams]);

  const remaining = formatRemaining(snapshot?.expiresAt ?? null, nowMs);
  const elapsed = formatElapsed(snapshot?.startedAt ?? null, nowMs);

  async function handleTogglePower() {
    if (!snapshot) return;
    if (snapshot.active) {
      const next = await stopEngine();
      setSnapshot(next);
    } else {
      const next = await startEngine(durationMinutes);
      setSnapshot(next);
    }
  }

  async function handleOpenSlackLogin(fresh = false) {
    setLaunchingSlack(true);
    setVerifyFeedback(null);
    try {
      await openSlackLogin(fresh);
    } catch (err) {
      setSlackLoginEvent({
        status: "error",
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setLaunchingSlack(false);
    }
  }

  async function handleOpenTeamsLogin(fresh = false) {
    setLaunchingTeams(true);
    try {
      await openTeamsLogin(fresh);
    } catch (err) {
      setTeamsLoginEvent({
        status: "error",
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setLaunchingTeams(false);
    }
  }

  async function handleDisconnectSlack() {
    const nextCfg = await disconnectSlack();
    setConfig(nextCfg);
    setSlackLoginEvent(null);
    setVerifyFeedback(null);
  }

  async function handleDisconnectTeams() {
    const nextCfg = await disconnectTeams();
    setConfig(nextCfg);
    setTeamsLoginEvent(null);
  }

  async function handleSaveAndVerify(e: React.FormEvent) {
    e.preventDefault();
    if (!config) return;
    setVerifying(true);
    setVerifyFeedback(null);
    try {
      const saved = await saveConfig(config);
      setConfig(saved);
      if (saved.token.trim()) {
        const identity = await testSlackConnection(saved);
        setVerifyFeedback({
          kind: "success",
          text: `Conectado como @${identity.user} en ${identity.team}.`,
        });
      } else {
        setVerifyFeedback({
          kind: "success",
          text: "Credenciales de Slack limpiadas.",
        });
      }
    } catch (err) {
      setVerifyFeedback({
        kind: "error",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setVerifying(false);
    }
  }

  async function patchConfig(next: AppConfig) {
    setConfig(next);
    try {
      const saved = await saveConfig(next);
      setConfig(saved);
    } catch {
      // Errors surface via logs/state
    }
  }

  function handleCopySnippet() {
    navigator.clipboard.writeText(DEVTOOLS_SNIPPET).then(() => {
      setCopiedSnippet(true);
      window.setTimeout(() => setCopiedSnippet(false), 1800);
    });
  }

  if (!snapshot || !config) {
    return (
      <div className="app-shell">
        <header className="titlebar" data-tauri-drag-region>
          <span className="brand" data-tauri-drag-region>
            <span className="brand-dot" />
            SlackOn
          </span>
        </header>
      </div>
    );
  }

  const slackRow = (() => {
    if (!hasSlack) return { text: "No conectado", tone: "" };
    if (!config.slackEnabled) return { text: "Desactivado", tone: "" };
    if (!snapshot.active) return { text: "En pausa", tone: "" };
    if (snapshot.slackStatus === "connected") {
      const rtt = snapshot.lastPongMs !== null ? ` · ${snapshot.lastPongMs} ms` : "";
      const pings = snapshot.pingCount > 0 ? ` (${snapshot.pingCount}${rtt})` : "";
      return {
        text: snapshot.slackPresence === "away" ? "Recuperando..." : `Activo${pings}`,
        tone: snapshot.slackPresence === "away" ? "warn" : "good",
      };
    }
    if (snapshot.slackStatus === "connecting" || snapshot.slackStatus === "reconnecting") {
      return { text: "Conectando...", tone: "warn" };
    }
    if (snapshot.slackStatus === "error") return { text: "Error", tone: "error" };
    return { text: "En pausa", tone: "" };
  })();

  const teamsRow = (() => {
    if (!hasTeams) return { text: "No conectado", tone: "" };
    if (!config.teamsEnabled) return { text: "Desactivado", tone: "" };
    if (!snapshot.active) return { text: "En pausa", tone: "" };
    if (snapshot.teamsStatus === "connected") {
      const label = translateTeamsPresence(snapshot.teamsPresence);
      const pulses =
        snapshot.teamsPulseCount > 0 ? ` · ${snapshot.teamsPulseCount} pulsos` : "";
      return { text: `${label}${pulses}`, tone: "good" };
    }
    if (snapshot.teamsStatus === "connecting") {
      return { text: "Iniciando sesión...", tone: "warn" };
    }
    if (snapshot.teamsStatus === "expired") {
      return { text: "Sesión expirada", tone: "error" };
    }
    if (snapshot.teamsStatus === "error") return { text: "Error", tone: "error" };
    return { text: "En pausa", tone: "" };
  })();

  const slackUserDisplay = snapshot.identity
    ? `@${snapshot.identity.user}`
    : "Sesión guardada";
  const slackTeamDisplay =
    snapshot.identity?.team || config.workspaceUrl || "Espacio de trabajo Slack";
  const teamsNameDisplay =
    snapshot.teamsIdentity?.name || config.teamsUserName || "Cuenta de Teams";
  const teamsEmailDisplay =
    snapshot.teamsIdentity?.email ||
    config.teamsUserEmail ||
    config.teamsUrl ||
    "Microsoft Teams Web";

  return (
    <div className="app-shell">
      <header className="titlebar" data-tauri-drag-region>
        <span className="brand" data-tauri-drag-region>
          <span className="brand-dot" data-state={dotState} />
          SlackOn
        </span>
        <span className="titlebar-status" data-tauri-drag-region>
          {titlebarStatus}
        </span>
      </header>

      <nav className="nav-wrap" aria-label="Secciones de SlackOn">
        <div className="segmented-tabs" role="tablist">
          <button
            type="button"
            role="tab"
            className="segmented-tab"
            aria-selected={tab === "control"}
            onClick={() => setTab("control")}
          >
            <Radio size={14} />
            Control
          </button>
          <button
            type="button"
            role="tab"
            className="segmented-tab"
            aria-selected={tab === "connection"}
            onClick={() => setTab("connection")}
          >
            <KeyRound size={14} />
            Conexión
          </button>
          <button
            type="button"
            role="tab"
            className="segmented-tab"
            aria-selected={tab === "schedule"}
            onClick={() => setTab("schedule")}
          >
            <CalendarClock size={14} />
            Horario
          </button>
        </div>
      </nav>

      <main className="content">
        {tab === "control" && (
          <>
            <section className="power-panel" data-active={snapshot.active}>
              <div className="power-header">
                <div className="power-copy">
                  <h1>{heroTitle}</h1>
                  <p>{heroSubtitle}</p>
                </div>
                <button
                  type="button"
                  className="power-button"
                  data-active={snapshot.active}
                  onClick={handleTogglePower}
                  aria-label={snapshot.active ? "Pausar SlackOn" : "Activar SlackOn"}
                  title={snapshot.active ? "Pausar" : "Activar"}
                >
                  <Power size={24} strokeWidth={2.2} />
                </button>
              </div>

              <div>
                <span className="field-label">Duración de la sesión</span>
                <div className="duration-group" role="radiogroup" aria-label="Duración">
                  {DURATION_OPTIONS.map((opt) => (
                    <label key={opt.label} className="duration-option">
                      <input
                        type="radio"
                        name="duration"
                        checked={durationMinutes === opt.minutes}
                        onChange={() => setDurationMinutes(opt.minutes)}
                      />
                      {opt.label}
                    </label>
                  ))}
                </div>
              </div>

              {snapshot.active && (
                <div className="timer-banner">
                  <span>{remaining ? "Tiempo restante" : "Tiempo activo"}</span>
                  <span className="timer-value">{remaining ?? elapsed ?? "0s"}</span>
                </div>
              )}
            </section>

            {snapshot.lastError && (
              <div className="notice error" role="alert">
                <AlertTriangle size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                <div>
                  <div>Slack: {snapshot.lastError}</div>
                  <button
                    type="button"
                    className="notice-action"
                    onClick={() => handleOpenSlackLogin(true)}
                  >
                    Volver a iniciar sesión en Slack
                  </button>
                </div>
              </div>
            )}

            {snapshot.teamsLastError && (
              <div className="notice error" role="alert">
                <AlertTriangle size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                <div>
                  <div>Teams: {snapshot.teamsLastError}</div>
                  <button
                    type="button"
                    className="notice-action"
                    onClick={() => handleOpenTeamsLogin(false)}
                  >
                    Iniciar sesión en Microsoft Teams
                  </button>
                </div>
              </div>
            )}

            {!hasAnyService && (
              <div className="notice warn">
                <LogIn size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                <div>
                  <div>
                    Inicia sesión en Slack o Microsoft Teams para mantener tu presencia
                    activa aunque bloquees la laptop.
                  </div>
                  <div className="notice-actions">
                    <button
                      type="button"
                      className="notice-action"
                      onClick={() => handleOpenSlackLogin(false)}
                    >
                      Conectar Slack
                    </button>
                    <button
                      type="button"
                      className="notice-action"
                      onClick={() => handleOpenTeamsLogin(false)}
                    >
                      Conectar Teams
                    </button>
                  </div>
                </div>
              </div>
            )}

            <section className="section-block">
              <h2 className="section-heading">Estado en tiempo real</h2>
              <div className="detail-list">
                <div className="detail-row">
                  <span className="detail-key">
                    <MessageSquare size={14} />
                    Slack
                  </span>
                  <span className={`detail-val ${slackRow.tone}`}>{slackRow.text}</span>
                </div>

                <div className="detail-row">
                  <span className="detail-key">
                    <Users size={14} />
                    Microsoft Teams
                  </span>
                  <span className={`detail-val ${teamsRow.tone}`}>{teamsRow.text}</span>
                </div>

                <div className="detail-row">
                  <span className="detail-key">
                    <Zap size={14} />
                    Reposo del sistema
                  </span>
                  <span
                    className={`detail-val ${snapshot.caffeinateActive ? "good" : ""}`}
                  >
                    {snapshot.caffeinateActive
                      ? config.preventDisplaySleep
                        ? "Sistema y pantalla activos"
                        : "Bloqueado (caffeinate activo)"
                      : "Comportamiento normal"}
                  </span>
                </div>

                <div className="detail-row">
                  <span className="detail-key">
                    {snapshot.screenLocked ? <Lock size={14} /> : <LockOpen size={14} />}
                    Estado de pantalla
                  </span>
                  <span className="detail-val">
                    {snapshot.screenLocked ? "Bloqueada" : "Desbloqueada"}
                  </span>
                </div>
              </div>
            </section>
          </>
        )}

        {tab === "connection" && (
          <>
            {/* Slack connection */}
            <section className="connect-panel">
              <div className="service-header">
                <h2 className="service-title">Slack</h2>
                {hasSlack && (
                  <label className="switch" title="Incluir Slack al activar">
                    <input
                      type="checkbox"
                      checked={config.slackEnabled}
                      onChange={(e) =>
                        patchConfig({ ...config, slackEnabled: e.target.checked })
                      }
                    />
                    <span className="switch-track">
                      <span className="switch-thumb" />
                    </span>
                  </label>
                )}
              </div>

              {!hasSlack ? (
                <>
                  <p>
                    Inicia sesión con tu correo, Google o SSO. SlackOn sostendrá tu
                    punto verde vía WebSocket directo aunque bloquees la Mac.
                  </p>
                  <button
                    type="button"
                    className="primary-btn"
                    disabled={launchingSlack}
                    onClick={() => handleOpenSlackLogin(false)}
                  >
                    <LogIn size={16} />
                    {launchingSlack ? "Abriendo Slack..." : "Iniciar sesión con Slack"}
                  </button>
                </>
              ) : (
                <>
                  <div className="account-summary">
                    <div className="account-avatar">
                      {slackUserDisplay.replace(/^@/, "").charAt(0).toUpperCase()}
                    </div>
                    <div className="account-meta">
                      <span className="account-name">{slackUserDisplay}</span>
                      <span className="account-team">{slackTeamDisplay}</span>
                    </div>
                  </div>
                  <div className="service-actions">
                    <button
                      type="button"
                      className="compact-secondary-btn"
                      disabled={launchingSlack}
                      onClick={() => handleOpenSlackLogin(true)}
                    >
                      <RefreshCw size={13} />
                      Cambiar cuenta
                    </button>
                    <button
                      type="button"
                      className="danger-text-btn"
                      onClick={handleDisconnectSlack}
                    >
                      Desconectar
                    </button>
                  </div>
                </>
              )}
            </section>

            {slackLoginEvent && slackLoginEvent.message && (
              <div
                className={`notice ${
                  slackLoginEvent.status === "error"
                    ? "error"
                    : slackLoginEvent.status === "connected"
                      ? "success"
                      : ""
                }`}
                role="status"
              >
                {slackLoginEvent.status === "error" ? (
                  <AlertTriangle size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                ) : slackLoginEvent.status === "connected" ? (
                  <CheckCircle2 size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                ) : (
                  <Activity size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                )}
                <div>{slackLoginEvent.message}</div>
              </div>
            )}

            {/* Microsoft Teams connection */}
            <section className="connect-panel">
              <div className="service-header">
                <h2 className="service-title">Microsoft Teams</h2>
                {hasTeams && (
                  <label className="switch" title="Incluir Teams al activar">
                    <input
                      type="checkbox"
                      checked={config.teamsEnabled}
                      onChange={(e) =>
                        patchConfig({ ...config, teamsEnabled: e.target.checked })
                      }
                    />
                    <span className="switch-track">
                      <span className="switch-thumb" />
                    </span>
                  </label>
                )}
              </div>

              {!hasTeams ? (
                <>
                  <p>
                    Inicia sesión con tu cuenta de Microsoft (trabajo, escuela o
                    personal). Teams permanecerá activo en segundo plano con renovación
                    automática de sesión.
                  </p>
                  <button
                    type="button"
                    className="primary-btn"
                    disabled={launchingTeams}
                    onClick={() => handleOpenTeamsLogin(false)}
                  >
                    <LogIn size={16} />
                    {launchingTeams
                      ? "Abriendo Microsoft Teams..."
                      : "Iniciar sesión con Microsoft Teams"}
                  </button>
                </>
              ) : (
                <>
                  <div className="account-summary">
                    <div className="account-avatar">
                      {teamsNameDisplay.charAt(0).toUpperCase()}
                    </div>
                    <div className="account-meta">
                      <span className="account-name">{teamsNameDisplay}</span>
                      <span className="account-team">{teamsEmailDisplay}</span>
                    </div>
                  </div>
                  <div className="service-actions">
                    <button
                      type="button"
                      className="compact-secondary-btn"
                      onClick={() => showTeamsWindow()}
                    >
                      <ExternalLink size={13} />
                      Ver ventana
                    </button>
                    <button
                      type="button"
                      className="compact-secondary-btn"
                      disabled={launchingTeams}
                      onClick={() => handleOpenTeamsLogin(true)}
                    >
                      <RefreshCw size={13} />
                      Cambiar cuenta
                    </button>
                    <button
                      type="button"
                      className="danger-text-btn"
                      onClick={handleDisconnectTeams}
                    >
                      Desconectar
                    </button>
                  </div>
                </>
              )}
            </section>

            {teamsLoginEvent && teamsLoginEvent.message && (
              <div
                className={`notice ${
                  teamsLoginEvent.status === "error" ||
                  teamsLoginEvent.status === "expired"
                    ? "error"
                    : teamsLoginEvent.status === "connected"
                      ? "success"
                      : ""
                }`}
                role="status"
              >
                {teamsLoginEvent.status === "error" ||
                teamsLoginEvent.status === "expired" ? (
                  <AlertTriangle size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                ) : teamsLoginEvent.status === "connected" ? (
                  <CheckCircle2 size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                ) : (
                  <Activity size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                )}
                <div>{teamsLoginEvent.message}</div>
              </div>
            )}

            {/* Advanced manual Slack fallback */}
            <details className="guide-details">
              <summary>
                <span>Configuración manual de Slack (avanzado)</span>
                <ChevronDown size={15} />
              </summary>
              <div className="guide-body">
                <form className="form-stack" onSubmit={handleSaveAndVerify}>
                  <div className="input-group">
                    <label htmlFor="workspace-input">Espacio de trabajo</label>
                    <input
                      id="workspace-input"
                      type="text"
                      className="text-input"
                      placeholder="mi-empresa.slack.com"
                      value={config.workspaceUrl}
                      onChange={(e) =>
                        setConfig({ ...config, workspaceUrl: e.target.value })
                      }
                    />
                  </div>

                  <div className="input-group">
                    <label htmlFor="token-input">Token de sesión (xoxc o xoxp)</label>
                    <div className="input-wrap">
                      <input
                        id="token-input"
                        type={showToken ? "text" : "password"}
                        className="text-input with-action"
                        placeholder="xoxc-..."
                        value={config.token}
                        onChange={(e) =>
                          setConfig({ ...config, token: e.target.value })
                        }
                      />
                      <button
                        type="button"
                        className="icon-toggle"
                        onClick={() => setShowToken((v) => !v)}
                        aria-label={showToken ? "Ocultar token" : "Mostrar token"}
                      >
                        {showToken ? <EyeOff size={15} /> : <Eye size={15} />}
                      </button>
                    </div>
                  </div>

                  <div className="input-group">
                    <label htmlFor="cookie-input">Cookie d (necesaria con xoxc)</label>
                    <div className="input-wrap">
                      <input
                        id="cookie-input"
                        type={showCookie ? "text" : "password"}
                        className="text-input with-action"
                        placeholder="xoxd-..."
                        value={config.cookieD}
                        onChange={(e) =>
                          setConfig({ ...config, cookieD: e.target.value })
                        }
                      />
                      <button
                        type="button"
                        className="icon-toggle"
                        onClick={() => setShowCookie((v) => !v)}
                        aria-label={showCookie ? "Ocultar cookie" : "Mostrar cookie"}
                      >
                        {showCookie ? <EyeOff size={15} /> : <Eye size={15} />}
                      </button>
                    </div>
                  </div>

                  <button type="submit" className="secondary-btn" disabled={verifying}>
                    {verifying ? "Verificando sesión..." : "Guardar y verificar manualmente"}
                  </button>
                </form>

                {verifyFeedback && (
                  <div className={`notice ${verifyFeedback.kind}`} role="status">
                    {verifyFeedback.kind === "success" ? (
                      <CheckCircle2 size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                    ) : (
                      <AlertTriangle size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                    )}
                    <div>{verifyFeedback.text}</div>
                  </div>
                )}

                <div className="code-snippet">{DEVTOOLS_SNIPPET}</div>
                <div>
                  <button
                    type="button"
                    className="text-btn"
                    onClick={handleCopySnippet}
                  >
                    {copiedSnippet ? <Check size={14} /> : <Copy size={14} />}
                    {copiedSnippet ? "Comando copiado" : "Copiar comando de Consola"}
                  </button>
                </div>
              </div>
            </details>
          </>
        )}

        {tab === "schedule" && (
          <>
            <section className="section-block">
              <h2 className="section-heading">Horario automático</h2>

              <div className="setting-row">
                <div className="setting-copy">
                  <span className="setting-title">Activar por horario laboral</span>
                  <span className="setting-desc">
                    Enciende y detiene SlackOn automáticamente según tu jornada.
                  </span>
                </div>
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={config.schedule.enabled}
                    onChange={(e) =>
                      patchConfig({
                        ...config,
                        schedule: { ...config.schedule, enabled: e.target.checked },
                      })
                    }
                  />
                  <span className="switch-track">
                    <span className="switch-thumb" />
                  </span>
                </label>
              </div>

              <div className="weekday-grid" role="group" aria-label="Días activos">
                {WEEKDAYS.map((day) => {
                  const checked = config.schedule.days.includes(day.id);
                  return (
                    <label key={day.id} className="day-toggle">
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={(e) => {
                          const nextDays = e.target.checked
                            ? [...config.schedule.days, day.id]
                            : config.schedule.days.filter((d) => d !== day.id);
                          patchConfig({
                            ...config,
                            schedule: { ...config.schedule, days: nextDays },
                          });
                        }}
                      />
                      {day.label}
                    </label>
                  );
                })}
              </div>

              <div className="time-grid">
                <div className="input-group">
                  <label htmlFor="start-time">Inicio</label>
                  <input
                    id="start-time"
                    type="time"
                    className="text-input"
                    value={config.schedule.startTime}
                    onChange={(e) =>
                      patchConfig({
                        ...config,
                        schedule: { ...config.schedule, startTime: e.target.value },
                      })
                    }
                  />
                </div>
                <div className="input-group">
                  <label htmlFor="end-time">Fin</label>
                  <input
                    id="end-time"
                    type="time"
                    className="text-input"
                    value={config.schedule.endTime}
                    onChange={(e) =>
                      patchConfig({
                        ...config,
                        schedule: { ...config.schedule, endTime: e.target.value },
                      })
                    }
                  />
                </div>
              </div>
            </section>

            <section className="section-block">
              <h2 className="section-heading">Energía y latido</h2>

              <div className="setting-row">
                <div className="setting-copy">
                  <span className="setting-title">Evitar reposo al bloquear</span>
                  <span className="setting-desc">
                    Mantiene la CPU y el Wi-Fi activos con la pantalla bloqueada.
                  </span>
                </div>
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={config.preventSystemSleep}
                    onChange={(e) =>
                      patchConfig({
                        ...config,
                        preventSystemSleep: e.target.checked,
                      })
                    }
                  />
                  <span className="switch-track">
                    <span className="switch-thumb" />
                  </span>
                </label>
              </div>

              <div className="setting-row">
                <div className="setting-copy">
                  <span className="setting-title">Mantener pantalla encendida</span>
                  <span className="setting-desc">
                    Opcional. Desactívalo si bloqueas la laptop manualmente.
                  </span>
                </div>
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={config.preventDisplaySleep}
                    onChange={(e) =>
                      patchConfig({
                        ...config,
                        preventDisplaySleep: e.target.checked,
                      })
                    }
                  />
                  <span className="switch-track">
                    <span className="switch-thumb" />
                  </span>
                </label>
              </div>

              <div className="setting-row">
                <div className="setting-copy">
                  <span className="setting-title">Intervalo de latido</span>
                  <span className="setting-desc">
                    Frecuencia de confirmación de actividad para Slack y Teams.
                  </span>
                </div>
                <select
                  className="select-input"
                  style={{ width: 96 }}
                  value={config.pingIntervalSecs}
                  onChange={(e) =>
                    patchConfig({
                      ...config,
                      pingIntervalSecs: Number(e.target.value),
                    })
                  }
                >
                  <option value={20}>20 s</option>
                  <option value={25}>25 s</option>
                  <option value={30}>30 s</option>
                  <option value={45}>45 s</option>
                </select>
              </div>
            </section>

            <section className="section-block">
              <div className="log-header">
                <h2 className="section-heading">Registro de actividad</h2>
                <button
                  type="button"
                  className="text-btn"
                  onClick={() => clearLogs().then(setSnapshot)}
                >
                  <Trash2 size={13} />
                  Limpiar
                </button>
              </div>
              <div className="log-list">
                {snapshot.logs.length === 0 ? (
                  <div className="detail-row">
                    <span className="detail-key">Sin eventos registrados</span>
                  </div>
                ) : (
                  snapshot.logs.map((entry) => (
                    <div key={entry.id} className="log-item">
                      <span className="log-time">{entry.timestamp}</span>
                      <span className="log-msg" data-level={entry.level}>
                        {entry.message}
                      </span>
                    </div>
                  ))
                )}
              </div>
            </section>
          </>
        )}
      </main>
    </div>
  );
}
export default App;
