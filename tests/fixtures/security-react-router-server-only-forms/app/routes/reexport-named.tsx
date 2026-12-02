import { existsSync } from '../utils/reexport-named'

export default function R() {
	return <main>{String(existsSync('x'))}</main>
}
