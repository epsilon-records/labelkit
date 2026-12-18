import { mount } from 'svelte';
import Root from './Root.svelte';
import './fonts.css';
import './tokens.css';
import './app.css';

// Light by default; the theme switch applies the stored choice before the first paint.
const theme = localStorage.getItem('theme');
if (theme === 'dark' || theme === 'system') document.documentElement.dataset.theme = theme;

mount(Root, { target: document.getElementById('app')! });
