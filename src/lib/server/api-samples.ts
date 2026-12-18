/** Only catalogue reads use a placeholder. The public contract needs no credentials. */
export function readSamples(
	server: string,
	operation: {
		method: string;
		path: string;
		auth: string;
		parameters: { name: string; location: string; required: boolean }[];
	}
) {
	if (operation.method !== 'GET' || !server) return [];
	const query = new URLSearchParams();
	for (const p of operation.parameters) {
		if (p.location === 'query' && p.required) query.set(p.name, 'YOUR_' + p.name.toUpperCase());
	}
	const path = operation.path.replace(
		/\{(\w+)\}/g,
		(_, name: string) => 'YOUR_' + name.toUpperCase()
	);
	const url = server + path + (query.size ? '?' + query : '');
	const authenticated = operation.auth !== 'No authentication required.';
	const auth = 'Bearer YOUR_API_KEY';
	const headers = authenticated ? `{"Authorization": "${auth}"}` : '';
	return [
		{
			language: 'curl',
			code: `curl '${url}'${authenticated ? ` -H 'Authorization: ${auth}'` : ''}`
		},
		{
			language: 'JavaScript',
			code: `const response = await fetch("${url}"${headers ? `, { headers: ${headers} }` : ''});\nconsole.log(await response.text());`
		},
		{
			language: 'Python',
			code: `from urllib.request import Request, urlopen\n\nrequest = Request("${url}"${headers ? `, headers=${headers}` : ''})\nwith urlopen(request) as response:\n    print(response.read().decode())`
		}
	];
}
