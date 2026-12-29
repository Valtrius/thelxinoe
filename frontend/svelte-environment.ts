import type { Environment } from 'vitest/runtime';

/** Node with Svelte's browser build: the server build never runs effects. */
export default {
  name: 'svelte',
  viteEnvironment: 'client',
  setup: () => ({ teardown() {} }),
} satisfies Environment;
