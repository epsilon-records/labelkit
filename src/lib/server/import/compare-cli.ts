import { readFile } from 'node:fs/promises';
import { readErnUpload } from './ern-upload';
import { compareErn } from './compare';

try {
	const args = process.argv.slice(2);
	if (args.length !== 2)
		throw new Error('Usage: pnpm -s compare:ern <export.xml|export.zip> <store.json>');
	const [path, snapshot] = args;
	const documents = await readErnUpload(path, await readFile(path));
	const report = compareErn(documents, JSON.parse(await readFile(snapshot, 'utf8')));
	console.log(JSON.stringify(report, null, 2));
} catch (error) {
	console.error(error instanceof Error ? error.message : 'Comparison failed.');
	process.exitCode = 1;
}
