import { AI_USE_PARTS, AI_USE_VALUES, type AiUse, type AiUsePart } from '#lib/ai-use.js';

export type AiUseFields = { aiUse: AiUse | null; aiUseParts: AiUsePart[] };

/**
 * Read the AI-use declaration out of a form or API body. Returns undefined when the input says
 * nothing about it, so an edit that doesn't mention AI use leaves the declaration as it was.
 * An empty aiUse clears it back to "not declared". Parts come as an aiUseParts array (API) or as
 * aiPart_<part> checkboxes (form); throws a field-keyed message map on bad input.
 */
export function parseAiUse(
	input: Record<string, unknown>
): AiUseFields | undefined | { errors: Record<string, string> } {
	const hasPartBoxes = AI_USE_PARTS.some((p) => `aiPart_${p}` in input);
	if (!('aiUse' in input) && !('aiUseParts' in input) && !hasPartBoxes) return undefined;
	const raw = input.aiUse;
	if (raw !== undefined && raw !== null && typeof raw !== 'string')
		return { errors: { aiUse: 'AI use must be none, partly or all.' } };
	const trimmed = typeof raw === 'string' ? raw.trim() : '';
	if (trimmed !== '' && !(AI_USE_VALUES as readonly string[]).includes(trimmed))
		return { errors: { aiUse: 'AI use must be none, partly or all.' } };
	const aiUse = trimmed === '' ? null : (trimmed as AiUse);

	let parts: unknown[] = [];
	if ('aiUseParts' in input && input.aiUseParts !== null) {
		if (!Array.isArray(input.aiUseParts))
			return { errors: { aiUseParts: 'AI use parts must be a list.' } };
		parts = input.aiUseParts;
	}
	for (const p of AI_USE_PARTS) if (input[`aiPart_${p}`] === 'on') parts.push(p);
	const bad = parts.find((p) => !(AI_USE_PARTS as readonly string[]).includes(p as string));
	if (bad !== undefined)
		return { errors: { aiUseParts: `Parts must be from: ${AI_USE_PARTS.join(', ')}.` } };
	const unique = AI_USE_PARTS.filter((p) => parts.includes(p));
	if (unique.length && aiUse !== 'partly' && aiUse !== 'all')
		return {
			errors: { aiUseParts: 'Name the parts only when the recording is partly or fully AI.' }
		};
	return { aiUse, aiUseParts: unique };
}
