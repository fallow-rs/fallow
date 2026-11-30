import { readFileSync } from 'node:fs'
import { execSync } from 'node:child_process'

export function loader() {
	return readFileSync('/etc/hostname', 'utf8')
}

export default function Tools() {
	return <p>{String(execSync('date'))}</p>
}
