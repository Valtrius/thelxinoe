import { mount } from 'svelte';
import App from './App.svelte';
import './app.css';
import { desktop } from './lib/api';
import { markResizing } from './lib/live-resize';
// WebKitGTK looks system fonts up again for every new text size.
if (desktop) void import('@fontsource-variable/inter');
markResizing();
mount(App, { target: document.getElementById('app')! });
if (
  !('__TAURI_INTERNALS__' in window) &&
  'serviceWorker' in navigator &&
  window.isSecureContext
) {
  void navigator.serviceWorker
    .register('/sw.js', { updateViaCache: 'none' })
    .catch(() => {
      // Browser playback remains available when installation is disabled by policy.
    });
}
