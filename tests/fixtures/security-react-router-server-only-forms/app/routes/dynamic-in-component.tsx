import { useEffect } from 'react'

export default function R() {
	useEffect(() => {
		void import('node:fs').then((nodeFs) => nodeFs.existsSync('x'))
	}, [])
	return <main />
}
