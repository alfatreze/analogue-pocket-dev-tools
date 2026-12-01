import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
// `fs.allow` lets the dev server read the real fixtures in ../testdata (the dev mock uses them; production builds do not).
export default defineConfig({
  plugins: [svelte()],
  resolve: {
    alias: {
      '@ui': fileURLToPath(new URL('./src/lib/ui', import.meta.url)),
    },
  },
  server: { fs: { allow: ['..'] } },
});
