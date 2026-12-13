import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vite';

// Tauri serves the built files from dist/; in development it opens the dev server below.
export default defineConfig({
	plugins: [svelte()],
	clearScreen: false,
	server: { port: 5174, strictPort: true },
	build: { target: 'safari15', outDir: 'dist', emptyOutDir: true }
});
