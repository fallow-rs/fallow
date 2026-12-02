export async function loader() {
	const nodeFs = await import('node:fs')
	return { exists: nodeFs.existsSync('x') }
}

export default function R() {
	return <main />
}
