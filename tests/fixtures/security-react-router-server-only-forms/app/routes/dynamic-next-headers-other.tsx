import { useEffect } from 'react'

export default function R() {
	useEffect(() => {
		void (async () => {
			const { userAgent } = await import('next/headers')
			return userAgent
		})()
	}, [])
	return <main />
}
