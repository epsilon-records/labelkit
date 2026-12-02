import { expect, it } from 'vitest';
import { aiUseText } from './ai-use';

it('shows a recording without a declaration as not declared, never as no AI', () => {
	expect(aiUseText(null)).toBe('Not declared');
	expect(aiUseText(null, ['vocals'])).toBe('Not declared');
	expect(aiUseText('something-else')).toBe('Not declared');
	expect(aiUseText('none')).toBe('Not made with generative AI');
});
it('names the declared parts in a fixed order', () => {
	expect(aiUseText('partly', ['post_production', 'vocals'])).toBe(
		'Partly made with generative AI: vocals, post-production'
	);
	expect(aiUseText('all', [])).toBe('Fully made with generative AI');
});
