import { existsSync } from '../utils/static-control'

export default function R() {
	return <main>{String(existsSync('x'))}</main>
}
