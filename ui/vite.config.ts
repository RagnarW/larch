import { defineConfig } from 'vite';

// `npm run dev` serves the UI with hot reload and forwards /api to `larch serve --port $LARCH_PORT` (default 7880).
// The server answers only requests with no Origin or its own origin. The proxy sends the origin of the server in place
// of the origin of the dev server, and only of it: a request from another page keeps its origin, and the server
// refuses it.
const larch = `http://localhost:${process.env.LARCH_PORT ?? '7880'}`;
export default defineConfig({
  server: {
    proxy: {
      '/api': {
        target: larch,
        configure: proxy => proxy.on('proxyReq', (request, from) => {
          if (from.headers.origin === `http://${from.headers.host}`) request.setHeader('origin', larch);
        }),
      },
    },
  },
  build: { outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 2000 },
});
