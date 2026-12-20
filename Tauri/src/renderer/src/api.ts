import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import {
  cleanError,
  type ApiResult,
  type AppSettings,
  type BackendEvent,
  type CompleteResult,
  type DownloadOptions,
  type EngineInfo,
  type ResolveResult
} from '@shared/types'

// Tauri sends command errors as plain strings; keep the same ApiResult shape
// the Electron preload returned so the rest of the UI does not change.
async function call<T>(command: string, args?: Record<string, unknown>): Promise<ApiResult<T>> {
  try {
    return { ok: true, data: await invoke<T>(command, args) }
  } catch (error) {
    return { ok: false, error: cleanError(error) }
  }
}

export const api = {
  ping: (): Promise<ApiResult<EngineInfo>> => call<EngineInfo>('ping'),

  resolve: (urls: string[]): Promise<ApiResult<ResolveResult>> =>
    call<ResolveResult>('resolve', { urls }),

  download: (urls: string[], options: DownloadOptions): Promise<ApiResult<CompleteResult>> =>
    call<CompleteResult>('download', { urls, options }),

  cancel: (): Promise<ApiResult<null>> => call<null>('cancel'),

  getSettings: (): Promise<AppSettings> => invoke<AppSettings>('get_settings'),

  saveSettings: (patch: Partial<AppSettings>): Promise<AppSettings> =>
    invoke<AppSettings>('save_settings', { patch }),

  pickFolder: (): Promise<string | null> => invoke<string | null>('pick_folder'),

  openPath: (target: string): Promise<void> => invoke<void>('open_path', { target }),

  openExternal: (url: string): Promise<void> => invoke<void>('open_external', { url }),

  readClipboard: (): Promise<string> => invoke<string>('read_clipboard'),

  appVersion: (): Promise<string> => invoke<string>('app_version'),

  openLogs: (): Promise<void> => invoke<void>('open_logs'),

  onEvent: (callback: (event: BackendEvent) => void): (() => void) => {
    let disposed = false
    let unlisten: UnlistenFn | undefined

    void listen<BackendEvent>('backend:event', (event) => callback(event.payload)).then((stop) => {
      if (disposed) stop()
      else unlisten = stop
    })

    return () => {
      disposed = true
      unlisten?.()
    }
  }
}

export type Api = typeof api
