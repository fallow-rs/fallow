import { getConfig } from '../utils/reexport-server-module'

export default function R() {
	return <main>{getConfig().region}</main>
}
