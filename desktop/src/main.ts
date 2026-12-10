import { mount } from 'svelte';
import App from './App.svelte';
import './fonts.css';
import './tokens.css';
import './app.css';

// Light by default; the theme switch applies the stored choice before the first paint.
const theme = localStorage.getItem('theme');
if (theme === 'dark' || theme === 'system') document.documentElement.dataset.theme = theme;

mount(App, { target: document.getElementById('app')! });
