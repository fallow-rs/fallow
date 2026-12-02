import { nodeFs } from '../utils/reexport-star-as'

export default function R() {
	return <main>{String(nodeFs.existsSync('x'))}</main>
}
