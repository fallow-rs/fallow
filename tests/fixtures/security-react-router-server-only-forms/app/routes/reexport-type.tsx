import { x, type Stats } from '../utils/reexport-type'

export default function R(props: { s?: Stats }) {
	return <main>{x}{String(props.s)}</main>
}
