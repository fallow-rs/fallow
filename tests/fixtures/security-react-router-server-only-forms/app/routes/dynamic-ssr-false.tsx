import dynamic from 'next/dynamic'

const Panel = dynamic(() => import('node:fs'), { ssr: false })

export default function R() {
	return <main>{String(Panel)}</main>
}
