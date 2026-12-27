import { mount } from 'svelte';
import App from './App.svelte';
import './app.css';
import { linuxDesktop } from './lib/api';
// WebKitGTK looks system fonts up again for every new text size, which card
// grids reach on each frame of a resize.
if (linuxDesktop) void import('@fontsource-variable/inter');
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
