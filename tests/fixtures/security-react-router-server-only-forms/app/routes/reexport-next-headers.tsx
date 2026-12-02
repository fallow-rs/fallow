import { cookies } from '../utils/reexport-next-headers'

export default function R() {
	return <main>{String(cookies)}</main>
}
