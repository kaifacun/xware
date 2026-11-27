import { builtinModules } from 'node:module';
import { defineConfig } from 'vite';
import pkg from './package.json';

// 상태 앱의 main·preload (둘 다 cjs 한 파일씩). renderer 는 vite.renderer.config.ts
const entry = process.env.XWARE_ENTRY === 'preload' ? 'preload' : 'main';
export default defineConfig({
  define: { __XWARE_VERSION__: JSON.stringify(pkg.version) },
  build: {
    lib: { entry: `src/app/${entry}.ts`, formats: ['cjs'], fileName: () => `${entry}.cjs` },
    outDir: 'dist/app',
    emptyOutDir: false,
    minify: false,
    rollupOptions: { external: ['electron', ...builtinModules.flatMap((m) => [m, `node:${m}`])] },
  },
  resolve: { conditions: ['node'], mainFields: ['module', 'jsnext:main', 'jsnext'] },
});
