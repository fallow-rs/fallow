import { existsSync } from '../utils/reexport-star'

export default function R() {
	return <main>{String(existsSync('x'))}</main>
}
