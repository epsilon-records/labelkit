import { expect, it } from 'vitest';
import { parseAiUse } from './ai-use';

it('says nothing when the input does not mention AI use, so an edit leaves it alone', () => {
	expect(parseAiUse({ title: 'x' })).toBeUndefined();
});
it('an empty value clears the declaration back to not declared', () => {
	expect(parseAiUse({ aiUse: '' })).toEqual({ aiUse: null, aiUseParts: [] });
	expect(parseAiUse({ aiUse: null })).toEqual({ aiUse: null, aiUseParts: [] });
});
it('accepts none, partly and all, with parts from the API array or the form checkboxes', () => {
	expect(parseAiUse({ aiUse: 'none' })).toEqual({ aiUse: 'none', aiUseParts: [] });
	expect(parseAiUse({ aiUse: 'partly', aiUseParts: ['post_production', 'vocals'] })).toEqual({
		aiUse: 'partly',
		aiUseParts: ['vocals', 'post_production']
	});
	expect(parseAiUse({ aiUse: 'all', aiPart_instruments: 'on' })).toEqual({
		aiUse: 'all',
		aiUseParts: ['instruments']
	});
});
it('refuses unknown values and parts', () => {
	expect(parseAiUse({ aiUse: 'yes' })).toHaveProperty('errors.aiUse');
	expect(parseAiUse({ aiUse: 5 })).toHaveProperty('errors.aiUse');
	expect(parseAiUse({ aiUse: 'partly', aiUseParts: ['lyrics'] })).toHaveProperty(
		'errors.aiUseParts'
	);
	expect(parseAiUse({ aiUse: 'partly', aiUseParts: 'vocals' })).toHaveProperty('errors.aiUseParts');
});
it('refuses parts on a recording that is none or not declared', () => {
	expect(parseAiUse({ aiUse: 'none', aiUseParts: ['vocals'] })).toHaveProperty('errors.aiUseParts');
	expect(parseAiUse({ aiUse: '', aiPart_vocals: 'on' })).toHaveProperty('errors.aiUseParts');
});
