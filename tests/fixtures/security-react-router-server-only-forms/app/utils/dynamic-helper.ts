export async function exists() {
	const nodeFs = await import('node:fs')
	return nodeFs.existsSync('x')
}
