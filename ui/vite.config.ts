import { defineConfig } from 'vite';

// `npm run dev` serves the UI with hot reload and forwards /api to `larch serve --port $LARCH_PORT` (default 7880).
export default defineConfig({
  server: { proxy: { '/api': `http://localhost:${process.env.LARCH_PORT ?? '7880'}` } },
  build: { outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 2000 },
});
