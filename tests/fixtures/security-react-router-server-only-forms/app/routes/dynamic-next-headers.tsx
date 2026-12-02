import { useEffect } from 'react'

export default function R() {
	useEffect(() => {
		void (async () => {
			const { cookies } = await import('next/headers')
			return cookies()
		})()
	}, [])
	return <main />
}
