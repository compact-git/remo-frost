// Web アプリを web/dist にまとめる(Remo Host に埋め込まれる)
import { build } from 'esbuild';
import { cpSync, mkdirSync, rmSync, readFileSync, writeFileSync } from 'node:fs';
rmSync('dist', { recursive: true, force: true });
mkdirSync('dist');
for (const f of ['index.html', 'setup.html', 'style.css', 'icon.svg', 'manifest.webmanifest', 'icon-192.png', 'icon-512.png', 'apple-touch-icon.png']) cpSync(`src/${f}`, `dist/${f}`);
cpSync('node_modules/@novnc/novnc/LICENSE.txt', 'dist/noVNC-LICENSE.txt');
await build({ entryPoints: ['src/app.js'], bundle: true, format: 'esm', target: 'es2022', minify: true, outfile: 'dist/app.js', legalComments: 'external' });
// 更新したときに古い app.js / style.css が使われないよう、版番号を付けて読み込ませる
const v = JSON.parse(readFileSync('package.json', 'utf8')).version;
for (const f of ['dist/index.html', 'dist/setup.html']) {
  writeFileSync(f, readFileSync(f, 'utf8').replace('src="app.js"', `src="app.js?v=${v}"`).replace('href="style.css"', `href="style.css?v=${v}"`));
}
console.log('built', v);
