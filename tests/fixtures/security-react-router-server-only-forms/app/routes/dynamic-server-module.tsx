import { useEffect } from 'react'

export default function R() {
	useEffect(() => {
		void import('../utils/config.server').then((m) => m.getConfig())
	}, [])
	return <main />
}
