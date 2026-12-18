/** WCAG relative luminance, for a validated six-digit sRGB colour. */
export function luminance(hex: string) {
	const [r, g, b] = [1, 3, 5].map((i) => {
		const c = parseInt(hex.slice(i, i + 2), 16) / 255;
		return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
	});
	return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** The stronger of black and white always gives at least 4.5:1. */
export function onAccent(hex: string) {
	const l = luminance(hex) + 0.05;
	return l / 0.05 >= 1.05 / l ? '#000000' : '#ffffff';
}
