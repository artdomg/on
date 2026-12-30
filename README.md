# SlackOn

Aplicación de escritorio hecha con **Tauri v2** (Rust + React + TypeScript) que mantiene tu presencia de **Slack** y **Microsoft Teams** activa (punto verde / disponible) incluso cuando bloqueas la pantalla de tu laptop (`Cmd + Ctrl + Q`).

## Por qué funciona con la pantalla bloqueada

Cuando bloqueas tu Mac, macOS suspende el sistema y las apps de escritorio detectan el bloqueo para marcarte como ausente. **SlackOn** resuelve ambos puntos de forma nativa desde Rust:

- **Control de energía (`caffeinate -i -s -w <pid>`)**: impide que macOS entre en reposo de sistema y red al bloquear la pantalla, sin obligarte a dejar la pantalla encendida. Al cerrar o pausar SlackOn, macOS libera la restricción automáticamente.
- **Slack (WebSocket directo)**: mantiene una conexión WebSocket real (`client.getWebSocketURL` con respaldo en `rtm.connect`), latidos `ping`/`pong`, reconexión automática con backoff exponencial y verificación real de presencia.
- **Microsoft Teams (sesión persistente + latido nativo desde Rust)**: mantiene tu sesión de Teams Web en segundo plano (con renovación automática de tokens MSAL/Entra ID), simula visibilidad activa y envía pulsos periódicos desde Rust (inmunes a la suspensión de pestañas) junto con confirmación de `reportmyactivity`.
- **Ambos a la vez o por separado**: puedes activar solo Slack, solo Microsoft Teams o ambos simultáneamente bajo un mismo horario o temporizador.
- **Barra de menú de macOS (System Tray)**: cerrar la ventana minimiza la app a la barra superior sin interrumpir las sesiones.

## Requisitos

- Rust (`rustc` + `cargo`)
- Node.js + `pnpm`
- macOS (con soporte base para Linux/Windows)

## Uso en desarrollo

```bash
pnpm install
pnpm tauri dev
```

## Compilar app instalable (.app / .dmg)

```bash
pnpm tauri build
```

El paquete generado aparecerá en `src-tauri/target/release/bundle/`.

## Cómo conectar tu sesión de Slack

1. Abre **SlackOn** y pulsa **Iniciar sesión con Slack** (desde **Control** o la pestaña **Conexión**).
2. Inicia sesión en la ventana de Slack con tu correo, Google, Apple o SSO corporativo y abre tu espacio de trabajo.
3. SlackOn detectará tu sesión automáticamente, cerrará la ventana de inicio de sesión y activará tu presencia en verde. Las credenciales se almacenan únicamente en tu equipo con permisos `0600`.
4. Si prefieres introducir el token `xoxc-` y la cookie `d` manualmente, puedes desplegar **Configuración manual (avanzado)** en la pestaña **Conexión**.
