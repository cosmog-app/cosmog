import { invoke } from "@tauri-apps/api/core";
import type { ImportPreview } from "../types";

export function clearAppData(): Promise<void> {
  return invoke("clear_app_data");
}

export const exportConfig = (destPath: string): Promise<void> =>
  invoke("export_config", { destPath });

export const previewImport = (srcPath: string): Promise<ImportPreview> =>
  invoke("preview_import", { srcPath });

export const importConfig = (srcPath: string, fingerprint: string): Promise<void> =>
  invoke("import_config", { srcPath, fingerprint });
