export function isTauriRuntime(): boolean {
  return (
    typeof window !== 'undefined' &&
    Boolean((window as unknown as Record<string, unknown>).__TAURI_INTERNALS__)
  );
}

export async function pickLocalPathDialog(options: {
  title?: string;
  extensions?: string[];
  placeholder?: string;
}): Promise<string | null> {
  if (isTauriRuntime()) {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const selected = await open({
      multiple: false,
      title: options.title,
      filters: options.extensions
        ? [{ name: options.title ?? 'Files', extensions: options.extensions }]
        : undefined,
    });
    return typeof selected === 'string' ? selected : null;
  }

  // Browser preview fallback: prompt user for local path on the desktop machine
  const entered = window.prompt(
    `${options.title ?? 'Enter local file path on your PC'}:`,
    options.placeholder ?? '',
  );
  return entered && entered.trim() ? entered.trim() : null;
}

export async function openTextFileDialog(extensions = ['sql', 'txt']): Promise<{
  name: string;
  path: string | null;
  content: string;
} | null> {
  if (isTauriRuntime()) {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const { readTextFile } = await import('@tauri-apps/plugin-fs');
    const selected = await open({
      multiple: false,
      filters: [{ name: 'SQL Script', extensions }],
    });
    if (typeof selected !== 'string') return null;
    const content = await readTextFile(selected);
    return {
      name: selected.split(/[\\/]/).pop() ?? 'script.sql',
      path: selected,
      content,
    };
  }

  // Browser preview fallback using native HTML5 file picker
  return new Promise((resolve) => {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = extensions.map((e) => `.${e}`).join(',');
    input.onchange = async () => {
      const file = input.files?.[0];
      if (!file) {
        resolve(null);
        return;
      }
      const content = await file.text();
      resolve({
        name: file.name,
        path: null,
        content,
      });
    };
    input.click();
  });
}

export async function saveTextContentDialog(options: {
  defaultFileName: string;
  extension: string;
  content: string;
  existingPath?: string | null;
}): Promise<string | null> {
  if (isTauriRuntime()) {
    const { save } = await import('@tauri-apps/plugin-dialog');
    const { writeTextFile } = await import('@tauri-apps/plugin-fs');
    const target =
      options.existingPath ??
      (await save({
        defaultPath: options.defaultFileName,
        filters: [{ name: options.extension.toUpperCase(), extensions: [options.extension] }],
      }));
    if (!target) return null;
    await writeTextFile(target, options.content);
    return target;
  }

  // Browser preview fallback: trigger immediate file download
  const blob = new Blob([options.content], { type: 'text/plain;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = options.defaultFileName;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  URL.revokeObjectURL(url);
  return options.defaultFileName;
}

export async function pickUploadFileDialog(extensions: string[]): Promise<{
  name: string;
  filePath?: string | null;
  base64Content?: string | null;
} | null> {
  if (isTauriRuntime()) {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const selected = await open({
      multiple: false,
      filters: [{ name: 'Import File', extensions }],
    });
    if (typeof selected !== 'string') return null;
    return {
      name: selected.split(/[\\/]/).pop() ?? 'import_file',
      filePath: selected,
      base64Content: null,
    };
  }

  return new Promise((resolve) => {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = extensions.map((e) => `.${e}`).join(',');
    input.onchange = async () => {
      const file = input.files?.[0];
      if (!file) {
        resolve(null);
        return;
      }
      const buf = await file.arrayBuffer();
      const bytes = new Uint8Array(buf);
      let binary = '';
      const chunkSize = 0x8000;
      for (let i = 0; i < bytes.length; i += chunkSize) {
        binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
      }
      resolve({
        name: file.name,
        filePath: null,
        base64Content: btoa(binary),
      });
    };
    input.click();
  });
}

export function triggerBase64Download(base64: string, fileName: string, mimeType: string) {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  const blob = new Blob([bytes], { type: mimeType });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = fileName;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  URL.revokeObjectURL(url);
}
