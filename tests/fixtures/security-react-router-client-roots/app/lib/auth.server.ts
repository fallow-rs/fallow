import { readFileSync } from 'node:fs'

export function currentUser() {
	return { id: Number(readFileSync('/run/user-id', 'utf8')) }
}
