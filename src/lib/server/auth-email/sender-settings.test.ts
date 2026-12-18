import { randomBytes } from 'node:crypto';
import { expect, it, vi } from 'vitest';
import { parseKeyRing } from '../audiokit-credentials';
import { brandedSender } from './branding';
import { prepareSender, senderDomain } from './sender-settings';

const credentialsKey = 'test:' + randomBytes(32).toString('base64');
const ring = parseKeyRing(credentialsKey);
const domain = 'auth.example.com';
const orgId = 'a';
const proof = {
	control: { orgId, domain, verified: true },
	provider: { domain, verified: true },
	key: { domain, permission: 'sending_access', secret: 'mock-secret' }
};

it('accepts a bare domain and rejects URLs, headers, suffixes and platform hosts', async () => {
	expect(senderDomain(' Auth.Example.COM ')).toBe(domain);
	const verify = vi.fn();
	for (const bad of [
		'',
		'https://example.com',
		'a@example.com',
		'auth.example.com:25',
		'example.com/path',
		'example.com\r\nBcc: a@b.com',
		'co.uk',
		'github.io',
		'auth.labelkit.co',
		'a.netlify.app',
		'a.supabase.co',
		'127.0.0.1',
		'-bad.com',
		'a'.repeat(64) + '.com'
	]) {
		expect(await prepareSender(orgId, bad, ring, verify), bad).toBeNull();
	}
	expect(verify).not.toHaveBeenCalled();
});

it('requires independent tenant control, provider verification and an exact sending-only key', async () => {
	for (const evidence of [
		null,
		{ ...proof, control: { ...proof.control, orgId: 'b' } },
		{ ...proof, control: { ...proof.control, domain: 'example.com' } },
		{ ...proof, control: { ...proof.control, verified: false } },
		{ ...proof, provider: { domain, verified: false } },
		{ ...proof, provider: { domain: 'example.com', verified: true } },
		{ ...proof, key: { ...proof.key, domain: 'example.com' } },
		{ ...proof, key: { ...proof.key, permission: 'full_access' } },
		{ ...proof, key: { ...proof.key, secret: ' ' } }
	]) {
		expect(await prepareSender(orgId, domain, ring, async () => evidence)).toBeNull();
	}
	await expect(
		prepareSender(orgId, domain, ring, async () => {
			throw new Error(proof.key.secret);
		})
	).resolves.toBeNull();
});

it('seals for the hook and falls back on a tenant or domain swap', async () => {
	const verify = vi.fn(async () => proof);
	const row = await prepareSender(orgId, domain.toUpperCase(), ring, verify);
	expect(verify).toHaveBeenCalledWith({ orgId, domain });
	expect(row).toEqual({ orgId, domain, resendKeySealed: expect.any(String) });
	expect(JSON.stringify(row)).not.toContain(proof.key.secret);
	const brand = {
		orgId,
		name: 'Label',
		displayName: null,
		senderDomain: domain,
		senderKeySealed: row!.resendKeySealed
	};
	const opts = { credentialsKey, labelkitKey: 'mock-default' };
	expect(brandedSender(brand, opts)).toMatchObject({ sender: { domain }, key: proof.key.secret });
	for (const changed of [{ orgId: 'b' }, { senderDomain: 'example.com' }]) {
		expect(brandedSender({ ...brand, ...changed }, opts)).toMatchObject({
			sender: { domain: 'auth.labelkit.co' },
			key: opts.labelkitKey
		});
	}
});
