import { userAgent } from '../utils/reexport-next-headers-other'

export default function R() {
	return <main>{String(userAgent)}</main>
}
