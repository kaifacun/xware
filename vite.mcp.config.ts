import { builtinModules } from 'node:module';
import { defineConfig } from 'vite';
import pkg from './package.json';

// 에이전트가 node 로 띄우는 stdio MCP 서버 하나로 묶는다 (판본은 package.json 한 곳)
export default defineConfig({
  define: { __XWARE_VERSION__: JSON.stringify(pkg.version) },
  build: {
    lib: { entry: 'src/mcp/xware-mcp.ts', formats: ['cjs'], fileName: () => 'xware-mcp.cjs' },
    outDir: 'dist/mcp',
    emptyOutDir: true,
    minify: false,
    sourcemap: false,
    rollupOptions: { external: [...builtinModules.flatMap((m) => [m, `node:${m}`])] },
  },
  resolve: { conditions: ['node'], mainFields: ['module', 'jsnext:main', 'jsnext'] },
});
