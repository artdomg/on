import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AppConfig,
  EngineSnapshot,
  ServiceLoginEvent,
  SlackIdentity,
} from "./types";

const isTauri = (): boolean =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const defaultConfig: AppConfig = {
  workspaceUrl: "",
  token: "",
  cookieD: "",
  slackEnabled: true,
  teamsConnected: false,
  teamsEnabled: true,
  teamsUserName: "",
  teamsUserEmail: "",
  teamsUrl: "",
  preventSystemSleep: true,
  preventDisplaySleep: false,
  pingIntervalSecs: 25,
  schedule: {
    enabled: false,
    days: [1, 2, 3, 4, 5],
    startTime: "09:00",
    endTime: "18:00",
  },
};

let mockConfig: AppConfig = structuredClone(defaultConfig);
let mockSnapshot: EngineSnapshot = {
  active: false,
  mode: "keep_awake_only",
  connectionStatus: "idle",
  slackStatus: "idle",
  slackPresence: null,
  connectionCount: null,
  identity: null,
  lastPingAt: null,
  lastPongMs: null,
  pingCount: 0,
  lastError: null,
  teamsStatus: "idle",
  teamsPresence: null,
  teamsIdentity: null,
  teamsPulseCount: 0,
  teamsLastPulseMs: null,
  teamsLastError: null,
  caffeinateActive: false,
  screenLocked: false,
  startedAt: null,
  expiresAt: null,
  scheduleInWindow: false,
  logs: [
    {
      id: 1,
      timestamp: new Date().toTimeString().slice(0, 8),
      level: "info",
      message: "Vista previa en navegador. Ejecuta con Tauri para control real del sistema.",
    },
  ],
};

const mockListeners = new Set<(snap: EngineSnapshot) => void>();
const notifyMock = () => {
  const copy = structuredClone(mockSnapshot);
  mockListeners.forEach((fn) => fn(copy));
};

export async function getState(): Promise<EngineSnapshot> {
  if (!isTauri()) return structuredClone(mockSnapshot);
  return invoke<EngineSnapshot>("get_state");
}

export async function getConfig(): Promise<AppConfig> {
  if (!isTauri()) return structuredClone(mockConfig);
  return invoke<AppConfig>("get_config");
}

export async function saveConfig(config: AppConfig): Promise<AppConfig> {
  if (!isTauri()) {
    mockConfig = structuredClone(config);
    notifyMock();
    return structuredClone(mockConfig);
  }
  return invoke<AppConfig>("save_config", { config });
}

export async function testSlackConnection(
  config: AppConfig
): Promise<SlackIdentity> {
  if (!isTauri()) {
    if (!config.token.trim()) {
      throw new Error("Falta el token de Slack (xoxc- o xoxp-)");
    }
    const id: SlackIdentity = {
      user: "demo",
      team: config.workspaceUrl || "workspace.slack.com",
      userId: "U0000DEMO",
      teamId: "T0000DEMO",
      url: `https://${config.workspaceUrl || "workspace.slack.com"}/`,
    };
    mockSnapshot.identity = id;
    notifyMock();
    return id;
  }
  return invoke<SlackIdentity>("test_slack_connection", { config });
}

export async function startEngine(
  durationMinutes: number | null
): Promise<EngineSnapshot> {
  if (!isTauri()) {
    const now = new Date();
    const slackOn = mockConfig.slackEnabled && Boolean(mockConfig.token.trim());
    const teamsOn = mockConfig.teamsEnabled && mockConfig.teamsConnected;
    mockSnapshot = {
      ...mockSnapshot,
      active: true,
      caffeinateActive: mockConfig.preventSystemSleep,
      slackStatus: slackOn ? "connected" : "idle",
      teamsStatus: teamsOn ? "connected" : "idle",
      connectionStatus: slackOn || teamsOn ? "connected" : "keep_awake_only",
      slackPresence: slackOn ? "active" : null,
      teamsPresence: teamsOn ? "Available" : null,
      startedAt: now.toISOString(),
      expiresAt: durationMinutes
        ? new Date(now.getTime() + durationMinutes * 60_000).toISOString()
        : null,
      pingCount: slackOn ? 1 : 0,
      lastPongMs: slackOn ? 42 : null,
      teamsPulseCount: teamsOn ? 1 : 0,
    };
    notifyMock();
    return structuredClone(mockSnapshot);
  }
  return invoke<EngineSnapshot>("start_engine", { durationMinutes });
}

export async function stopEngine(): Promise<EngineSnapshot> {
  if (!isTauri()) {
    mockSnapshot = {
      ...mockSnapshot,
      active: false,
      caffeinateActive: false,
      connectionStatus: "idle",
      slackStatus: "idle",
      teamsStatus: "idle",
      startedAt: null,
      expiresAt: null,
      lastPongMs: null,
      teamsLastPulseMs: null,
    };
    notifyMock();
    return structuredClone(mockSnapshot);
  }
  return invoke<EngineSnapshot>("stop_engine");
}

export async function clearLogs(): Promise<EngineSnapshot> {
  if (!isTauri()) {
    mockSnapshot.logs = [];
    notifyMock();
    return structuredClone(mockSnapshot);
  }
  return invoke<EngineSnapshot>("clear_logs");
}

export async function openSlackLogin(fresh = false): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("open_slack_login", { fresh });
}

export async function disconnectSlack(): Promise<AppConfig> {
  if (!isTauri()) {
    mockConfig = { ...mockConfig, workspaceUrl: "", token: "", cookieD: "" };
    mockSnapshot = {
      ...mockSnapshot,
      identity: null,
      slackStatus: "idle",
      slackPresence: null,
      connectionCount: null,
    };
    notifyMock();
    return structuredClone(mockConfig);
  }
  return invoke<AppConfig>("disconnect_slack");
}

export async function openTeamsLogin(fresh = false): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("open_teams_login", { fresh });
}

export async function showTeamsWindow(): Promise<void> {
  if (!isTauri()) return;
  return invoke<void>("show_teams_window");
}

export async function disconnectTeams(): Promise<AppConfig> {
  if (!isTauri()) {
    mockConfig = {
      ...mockConfig,
      teamsConnected: false,
      teamsUserName: "",
      teamsUserEmail: "",
      teamsUrl: "",
    };
    mockSnapshot = {
      ...mockSnapshot,
      teamsIdentity: null,
      teamsStatus: "idle",
      teamsPresence: null,
      teamsPulseCount: 0,
    };
    notifyMock();
    return structuredClone(mockConfig);
  }
  return invoke<AppConfig>("disconnect_teams");
}

export async function subscribeEngineState(
  handler: (snapshot: EngineSnapshot) => void
): Promise<UnlistenFn> {
  if (!isTauri()) {
    mockListeners.add(handler);
    return () => {
      mockListeners.delete(handler);
    };
  }
  return listen<EngineSnapshot>("engine-state", (event) => {
    handler(event.payload);
  });
}

export async function subscribeSlackLogin(
  handler: (event: ServiceLoginEvent) => void
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<ServiceLoginEvent>("slack-login-event", (event) => {
    handler(event.payload);
  });
}

export async function subscribeTeamsLogin(
  handler: (event: ServiceLoginEvent) => void
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<ServiceLoginEvent>("teams-login-event", (event) => {
    handler(event.payload);
  });
}
