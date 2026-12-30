export interface ScheduleConfig {
  enabled: boolean;
  days: number[];
  startTime: string;
  endTime: string;
}

export interface AppConfig {
  workspaceUrl: string;
  token: string;
  cookieD: string;
  slackEnabled: boolean;

  teamsConnected: boolean;
  teamsEnabled: boolean;
  teamsUserName: string;
  teamsUserEmail: string;
  teamsUrl: string;

  preventSystemSleep: boolean;
  preventDisplaySleep: boolean;
  pingIntervalSecs: number;
  schedule: ScheduleConfig;
}

export interface SlackIdentity {
  user: string;
  team: string;
  userId: string;
  teamId: string;
  url: string;
}

export interface TeamsIdentity {
  name: string;
  email: string;
  url: string;
}

export interface LogEntry {
  id: number;
  timestamp: string;
  level: "info" | "success" | "warn" | "error" | string;
  message: string;
}

export interface EngineSnapshot {
  active: boolean;
  mode: "multi_session" | "slack_session" | "teams_session" | "keep_awake_only" | string;
  connectionStatus:
    | "idle"
    | "connecting"
    | "connected"
    | "reconnecting"
    | "keep_awake_only"
    | "error"
    | string;

  slackStatus: "idle" | "connecting" | "connected" | "reconnecting" | "error" | string;
  slackPresence: string | null;
  connectionCount: number | null;
  identity: SlackIdentity | null;
  lastPingAt: string | null;
  lastPongMs: number | null;
  pingCount: number;
  lastError: string | null;

  teamsStatus: "idle" | "connecting" | "connected" | "expired" | "error" | string;
  teamsPresence: string | null;
  teamsIdentity: TeamsIdentity | null;
  teamsPulseCount: number;
  teamsLastPulseMs: number | null;
  teamsLastError: string | null;

  caffeinateActive: boolean;
  screenLocked: boolean;
  startedAt: string | null;
  expiresAt: string | null;
  scheduleInWindow: boolean;
  logs: LogEntry[];
}

export interface ServiceLoginEvent {
  status: "opened" | "verifying" | "connected" | "expired" | "error" | "closed" | string;
  message: string | null;
}
