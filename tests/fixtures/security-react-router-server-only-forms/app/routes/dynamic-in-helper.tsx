import { exists } from '../utils/dynamic-helper'

export default function R() {
	return <main>{String(exists())}</main>
}
