/**
 * The label's own declaration of generative-AI use on a recording (shared decision 0110).
 * Values follow DDEX ContainsAI and YouTube's contains_ai column (none, partly, all). A recording
 * with no declaration is "not declared": it is stored as null and never exported as "none".
 */
export const AI_USE_VALUES = ['none', 'partly', 'all'] as const;
export type AiUse = (typeof AI_USE_VALUES)[number];
export const AI_USE_PARTS = ['vocals', 'instruments', 'post_production'] as const;
export type AiUsePart = (typeof AI_USE_PARTS)[number];

export const AI_USE_LABELS: Record<AiUse, string> = {
	all: 'Fully made with generative AI',
	partly: 'Partly made with generative AI',
	none: 'Not made with generative AI'
};
export const AI_USE_PART_LABELS: Record<AiUsePart, string> = {
	vocals: 'Vocals',
	instruments: 'Instruments',
	post_production: 'Post-production'
};

/** What to show for a recording, including the undeclared case. */
export function aiUseText(aiUse: string | null, parts: readonly string[] = []): string {
	if (aiUse !== 'none' && aiUse !== 'partly' && aiUse !== 'all') return 'Not declared';
	const label = AI_USE_LABELS[aiUse];
	const named = AI_USE_PARTS.filter((p) => parts.includes(p)).map((p) =>
		AI_USE_PART_LABELS[p].toLowerCase()
	);
	return named.length ? `${label}: ${named.join(', ')}` : label;
}
