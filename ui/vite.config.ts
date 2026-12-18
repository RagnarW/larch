import { defineConfig } from 'vite';

// `npm run dev` serves the UI with hot reload and forwards /api to `larch serve --port $LARCH_PORT` (default 7880).
// The server answers only requests with no Origin or its own origin: the proxy sends its origin in place of the origin
// of the dev server.
const larch = `http://localhost:${process.env.LARCH_PORT ?? '7880'}`;
export default defineConfig({
  server: {
    proxy: {
      '/api': {
        target: larch,
        configure: proxy => proxy.on('proxyReq', request => {
          if (request.getHeader('origin')) request.setHeader('origin', larch);
        }),
      },
    },
  },
  build: { outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 2000 },
});
