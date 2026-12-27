import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';

export default defineConfig({
	plugins: [
		sveltekit({
			compilerOptions: {
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true
			},
			// single-page app: pages load data from /api in the browser, so nginx (or `vite dev`) only serves static files
			adapter: adapter({ fallback: 'index.html' })
		})
	],
	server: { proxy: { '/api': { target: 'http://127.0.0.1:3000', ws: true } } }
});
