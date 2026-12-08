// Applies the theme a person chose before first paint, so pages don't flash. Light is what every
// visitor gets until they pick Dark or System on the switch (shared 0114): 'dark' is dark,
// 'system' follows the device (app.css), and no attribute is light. Loaded from <head> in
// app.html; ThemeSwitch.svelte writes the same key.
try {
	var t = localStorage.getItem('theme');
	if (t === 'dark' || t === 'system') document.documentElement.dataset.theme = t;
} catch (_e) {
	// Storage blocked: light.
}
